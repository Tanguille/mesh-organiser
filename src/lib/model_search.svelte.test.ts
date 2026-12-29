/**
 * Tests for the model search state module: every enabled site is queried in
 * parallel and shows its results as soon as it answers, a failure stays on its
 * own site, a newer search drops the older one's late answers, paging only
 * asks sites with more results, toggling a site hides or restores what it
 * already returned, and "free only" narrows each card to its free sources.
 * Library links are looked up per fetched page and added to the earlier ones,
 * and a lookup answered after a new search or a clear is dropped.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  ModelSearchPage,
  ModelSearchResult,
  ModelSiteInfo,
} from "#lib/api/shared/model_search_api";
import { configuration } from "#lib/configuration.svelte";
import {
  clearSearch,
  loadMore,
  modelSearch,
  runSearch,
  toggleSite,
  visibleResults,
} from "./model_search.svelte";

function siteInfo(site: string, usable = true): ModelSiteInfo {
  return {
    site,
    name: `${site} name`,
    home_url: `https://${site.toLowerCase()}.example`,
    credential_url: null,
    usable,
    direct_import: true,
  };
}

function result(
  site: string,
  id: string,
  overrides: Partial<ModelSearchResult> = {},
): ModelSearchResult {
  return {
    site,
    id,
    title: `Model ${id}`,
    author: `author-${id}`,
    thumbnail_url: null,
    page_url: `https://${site.toLowerCase()}.example/${id}`,
    license: null,
    free: true,
    tags: [],
    direct_import: true,
    ...overrides,
  };
}

function page(results: ModelSearchResult[], hasMore = false): ModelSearchPage {
  return { results, total: null, has_more: hasMore };
}

/** A promise the test settles by hand, to hold one site's answer back. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((onResolve, onReject) => {
    resolve = onResolve;
    reject = onReject;
  });

  return { promise, resolve, reject };
}

function fakeApi(
  search: (
    site: string,
    text: string,
    page: number,
  ) => Promise<ModelSearchPage>,
) {
  return {
    getSites: vi.fn(),
    search: vi.fn(search),
    getLinkedPages: vi.fn<(urls: string[]) => Promise<string[]>>(() =>
      Promise.resolve([]),
    ),
    importResult: vi.fn(),
  };
}

function visibleIds(): string[] {
  return visibleResults().map(
    (card) => `${card.primary.site}:${card.primary.id}`,
  );
}

describe("model search state", () => {
  beforeEach(() => {
    clearSearch();
    modelSearch.freeOnly = false;
    modelSearch.sites = [siteInfo("A"), siteInfo("B")];
    configuration.model_search_disabled_sites = [];
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("queries every site with page 1 and stores the first answer while another is pending", async () => {
    const pendingB = deferred<ModelSearchPage>();
    const api = fakeApi((site) =>
      site === "A"
        ? Promise.resolve(page([result("A", "1")]))
        : pendingB.promise,
    );
    modelSearch.text = "  benchy  ";

    const search = runSearch(api);
    await vi.waitFor(() =>
      expect(modelSearch.statusBySite.A?.state).toBe("done"),
    );

    expect(api.search).toHaveBeenCalledTimes(2);
    expect(api.search).toHaveBeenCalledWith("A", "benchy", 1);
    expect(api.search).toHaveBeenCalledWith("B", "benchy", 1);
    expect(modelSearch.resultsBySite.A).toEqual([result("A", "1")]);
    expect(modelSearch.statusBySite.B?.state).toBe("loading");

    pendingB.resolve(page([]));
    await search;
  });

  it("marks only the rejecting site failed, with the command error's inner message", async () => {
    const api = fakeApi((site) =>
      site === "A"
        ? Promise.resolve(page([result("A", "1")]))
        : Promise.reject({
            error_message: "Search failed",
            error_inner_message: "HTTP 503 from B",
          }),
    );
    modelSearch.text = "benchy";

    await runSearch(api);

    expect(modelSearch.statusBySite.A?.state).toBe("done");
    expect(modelSearch.statusBySite.B?.state).toBe("failed");
    expect(modelSearch.statusBySite.B?.error).toBe("HTTP 503 from B");
  });

  it("drops the late answers of a search that a newer one replaced", async () => {
    const first = deferred<ModelSearchPage>();
    const api = fakeApi((site, text) => {
      if (text === "first") {
        return site === "A" ? first.promise : Promise.resolve(page([]));
      }

      return Promise.resolve(page([result(site, "new")]));
    });
    modelSearch.text = "first";
    const firstSearch = runSearch(api);
    modelSearch.text = "second";
    await runSearch(api);

    first.resolve(page([result("A", "old")]));
    await firstSearch;

    expect(modelSearch.resultsBySite.A).toEqual([result("A", "new")]);
    expect(modelSearch.submittedText).toBe("second");
  });

  it.each([
    [
      "disabled in the configuration",
      () => {
        configuration.model_search_disabled_sites = ["B"];
      },
    ],
    [
      "not usable",
      () => {
        modelSearch.sites = [siteInfo("A"), siteInfo("B", false)];
      },
    ],
  ])("never queries a site that is %s", async (_case, arrange) => {
    arrange();
    const api = fakeApi(() => Promise.resolve(page([])));
    modelSearch.text = "benchy";

    await runSearch(api);

    expect(api.search).toHaveBeenCalledExactlyOnceWith("A", "benchy", 1);
  });

  it("loads page 2 only from sites with more results and appends them", async () => {
    const api = fakeApi((site, _text, pageNumber) =>
      Promise.resolve(
        page(
          [result(site, `${site}${pageNumber}`)],
          site === "A" && pageNumber === 1,
        ),
      ),
    );
    modelSearch.text = "benchy";
    await runSearch(api);
    api.search.mockClear();

    await loadMore(api);

    expect(api.search).toHaveBeenCalledExactlyOnceWith("A", "benchy", 2);
    expect(modelSearch.resultsBySite.A).toEqual([
      result("A", "A1"),
      result("A", "A2"),
    ]);
    expect(modelSearch.resultsBySite.B).toEqual([result("B", "B1")]);
  });

  it("hides and restores a toggled site's results without a new request", async () => {
    const api = fakeApi((site) => Promise.resolve(page([result(site, site)])));
    modelSearch.text = "benchy";
    await runSearch(api);
    api.search.mockClear();

    await toggleSite(api, "B");
    expect(configuration.model_search_disabled_sites).toEqual(["B"]);
    expect(visibleIds()).toEqual(["A:A"]);

    await toggleSite(api, "B");
    expect(configuration.model_search_disabled_sites).toEqual([]);
    expect(visibleIds()).toEqual(["A:A", "B:B"]);
    expect(api.search).not.toHaveBeenCalled();
  });

  it("queries a site turned on during a search once, for the current text", async () => {
    configuration.model_search_disabled_sites = ["B"];
    const pendingA = deferred<ModelSearchPage>();
    const api = fakeApi((site) =>
      site === "A"
        ? pendingA.promise
        : Promise.resolve(page([result(site, site)])),
    );
    modelSearch.text = "benchy";
    const search = runSearch(api);
    api.search.mockClear();

    await toggleSite(api, "B");
    pendingA.resolve(page([result("A", "A")]));
    await search;

    expect(api.search).toHaveBeenCalledExactlyOnceWith("B", "benchy", 1);
    expect(visibleIds()).toEqual(["A:A", "B:B"]);
  });

  it("retries a site whose next page failed on the following Load more", async () => {
    let failedOnce = false;
    const api = fakeApi((site, _text, pageNumber) => {
      if (site === "A" && pageNumber === 2 && !failedOnce) {
        failedOnce = true;
        return Promise.reject(new Error("timeout"));
      }

      // Only A's first page has more, so only A is ever Load more'd.
      const hasMore = site === "A" && pageNumber === 1;
      return Promise.resolve(
        page([result(site, `${site}${pageNumber}`)], hasMore),
      );
    });
    modelSearch.text = "benchy";
    await runSearch(api);
    api.search.mockClear();

    await loadMore(api);
    expect(modelSearch.statusBySite.A?.state).toBe("failed");
    expect(modelSearch.statusBySite.A?.hasMore).toBe(true);
    expect(modelSearch.resultsBySite.A).toEqual([result("A", "A1")]);
    api.search.mockClear();

    await loadMore(api);
    expect(api.search).toHaveBeenCalledExactlyOnceWith("A", "benchy", 2);
    expect(modelSearch.statusBySite.A?.state).toBe("done");
    expect(modelSearch.resultsBySite.A).toEqual([
      result("A", "A1"),
      result("A", "A2"),
    ]);
  });

  it("with free only, hides a paid-only card and makes a card's free source its primary", async () => {
    // One model on both sites (same title and author): paid with direct import
    // on A, free without it on B. Plus a model that is only paid, on A.
    const shared = { title: "Shared Benchy", author: "maker" };
    const paidShared = result("A", "1", { ...shared, free: false });
    const freeShared = result("B", "2", { ...shared, direct_import: false });
    const paidOnly = result("A", "3", { free: false });
    const api = fakeApi((site) =>
      Promise.resolve(
        page(site === "A" ? [paidShared, paidOnly] : [freeShared]),
      ),
    );
    modelSearch.text = "benchy";
    await runSearch(api);
    expect(visibleResults().map((card) => card.primary)).toEqual([
      paidShared,
      paidOnly,
    ]);

    modelSearch.freeOnly = true;

    expect(visibleResults()).toEqual([
      { primary: freeShared, sources: [freeShared] },
    ]);
  });

  it("looks up only the loaded page's links and adds them to the earlier ones", async () => {
    modelSearch.sites = [siteInfo("A")];
    const api = fakeApi((site, _text, pageNumber) =>
      Promise.resolve(page([result(site, `${pageNumber}`)], pageNumber === 1)),
    );
    api.getLinkedPages.mockImplementation((urls) => Promise.resolve(urls));
    modelSearch.text = "benchy";
    await runSearch(api);

    await loadMore(api);

    expect(api.getLinkedPages).toHaveBeenLastCalledWith([
      "https://a.example/2",
    ]);
    await vi.waitFor(() =>
      expect(modelSearch.linkedPages).toEqual([
        "https://a.example/1",
        "https://a.example/2",
      ]),
    );
  });

  it.each([
    ["a new search", runSearch],
    ["clearing", clearSearch],
  ])("drops a library lookup answered after %s", async (_case, replace) => {
    modelSearch.sites = [siteInfo("A")];
    const lookup = deferred<string[]>();
    const api = fakeApi(() => Promise.resolve(page([result("A", "1")])));
    api.getLinkedPages.mockReturnValueOnce(lookup.promise);
    modelSearch.text = "benchy";
    await runSearch(api);
    expect(api.getLinkedPages).toHaveBeenCalledTimes(1);
    await replace(api);

    lookup.resolve(["https://a.example/old"]);
    await lookup.promise;

    expect(modelSearch.linkedPages).toEqual([]);
  });
});
