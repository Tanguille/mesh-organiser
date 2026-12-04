// @vitest-environment jsdom
/**
 * Behaviour tests for the model site search: a search runs only on submit,
 * once per enabled site; a card imports its primary source or opens the page
 * in the built-in browser, and never opens a non-https URL; a failed site and a
 * site without its API key show it on their chip; "Free only" hides paid cards,
 * "Load more" asks for the next page, and a search with every site disabled
 * says so. A card with any source already linked in the library says
 * "In library": a failed lookup only leaves the badge out, a new search drops
 * the old links, and a remount with kept results asks again.
 */

import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/svelte";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { getContainer, resetContainer } from "#lib/api/dependency_injection";
import { IInternalBrowserApi } from "#lib/api/shared/internal_browser_api";
import type {
  ModelSearchPage,
  ModelSearchResult,
  ModelSiteInfo,
} from "#lib/api/shared/model_search_api";
import { configuration } from "#lib/configuration.svelte";
import { clearSearch, modelSearch } from "#lib/model_search.svelte";
import ModelSiteSearch from "./model-site-search.svelte";

vi.hoisted(() => {
  // jsdom has no matchMedia; svelte/reactivity touches it at import time.
  window.matchMedia ??= (query: string) =>
    ({
      matches: false,
      media: query,
      addEventListener() {},
      removeEventListener() {},
    }) as unknown as MediaQueryList;
});
const toastPromise = vi.hoisted(() => vi.fn());
vi.mock("svelte-sonner", () => ({ toast: { promise: toastPromise } }));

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

function fakeApi(
  sites: ModelSiteInfo[],
  search: (site: string) => Promise<ModelSearchPage> = () =>
    Promise.resolve({ results: [], total: 0, has_more: false }),
) {
  return {
    getSites: vi.fn().mockResolvedValue(sites),
    search: vi.fn(search),
    getLinkedPages: vi.fn<(urls: string[]) => Promise<string[]>>(() =>
      Promise.resolve([]),
    ),
    importResult: vi.fn().mockResolvedValue(undefined),
  };
}

function onePage(results: ModelSearchResult[]) {
  return () => Promise.resolve({ results, total: null, has_more: false });
}

// The title is a direct child of its card.
function cardOf(title: string): HTMLElement {
  return screen.getByText(title).parentElement!;
}

const browser = { openInternalBrowser: vi.fn().mockResolvedValue(undefined) };

async function renderAndSearch(api: ReturnType<typeof fakeApi>) {
  render(ModelSiteSearch, { api });
  // The chips appear once the sites have loaded.
  await screen.findByRole("button", { name: /A name/ });
  await fireEvent.input(screen.getByLabelText("Search model sites"), {
    target: { value: "benchy" },
  });
  await fireEvent.click(screen.getByRole("button", { name: "Search" }));
}

beforeEach(() => {
  clearSearch();
  modelSearch.sites = [];
  modelSearch.freeOnly = false;
  configuration.model_search_disabled_sites = [];
  getContainer().addSingleton(IInternalBrowserApi, browser);
});

afterEach(() => {
  cleanup();
  resetContainer();
  vi.clearAllMocks();
});

it("searches each enabled site once on submit, and not while typing", async () => {
  configuration.model_search_disabled_sites = ["C"];
  const api = fakeApi([siteInfo("A"), siteInfo("B"), siteInfo("C")]);
  render(ModelSiteSearch, { api });
  await screen.findByRole("button", { name: /A name/ });

  await fireEvent.input(screen.getByLabelText("Search model sites"), {
    target: { value: "benchy" },
  });
  expect(api.search).not.toHaveBeenCalled();

  await fireEvent.click(screen.getByRole("button", { name: "Search" }));

  await waitFor(() => expect(api.search).toHaveBeenCalledTimes(2));
  expect(api.search).toHaveBeenCalledWith("A", "benchy", 1);
  expect(api.search).toHaveBeenCalledWith("B", "benchy", 1);
});

it("imports the primary source of a direct-import result", async () => {
  const model = result("A", "1");
  const api = fakeApi([siteInfo("A")], onePage([model]));
  await renderAndSearch(api);

  await fireEvent.click(await screen.findByRole("button", { name: "Import" }));

  await waitFor(() =>
    expect(api.importResult).toHaveBeenCalledExactlyOnceWith(model),
  );
  expect(browser.openInternalBrowser).not.toHaveBeenCalled();
});

it("opens the page of a result without direct import in the built-in browser", async () => {
  const model = result("A", "1", { direct_import: false });
  const api = fakeApi([siteInfo("A")], onePage([model]));
  await renderAndSearch(api);

  await fireEvent.click(
    await screen.findByRole("button", { name: "Open page" }),
  );

  await waitFor(() =>
    expect(browser.openInternalBrowser).toHaveBeenCalledExactlyOnceWith(
      "https://a.example/1",
    ),
  );
  expect(api.importResult).not.toHaveBeenCalled();
});

it("never opens a javascript: page URL", async () => {
  const model = result("A", "1", {
    direct_import: false,
    page_url: "javascript:alert(1)",
  });
  const api = fakeApi([siteInfo("A")], onePage([model]));
  await renderAndSearch(api);

  await fireEvent.click(
    await screen.findByRole("button", { name: "Open page" }),
  );
  // The card's source chip opens the same URL.
  await fireEvent.click(screen.getByRole("button", { name: "A name" }));

  expect(browser.openInternalBrowser).not.toHaveBeenCalled();
});

it("shows a failed site on its chip, with the error as the title", async () => {
  const api = fakeApi([siteInfo("A")], () =>
    Promise.reject({
      error_message: "Search failed",
      error_inner_message: "HTTP 503 from A",
    }),
  );
  await renderAndSearch(api);

  const chip = await screen.findByRole("button", { name: /failed/ });

  expect(chip.textContent).toContain("A name · failed");
  expect(chip.getAttribute("title")).toBe("HTTP 503 from A");
});

it("disables the chip of a site that needs an API key", async () => {
  const api = fakeApi([siteInfo("A"), siteInfo("B", false)]);
  render(ModelSiteSearch, { api });

  const chip = (await screen.findByRole("button", {
    name: /B name/,
  })) as HTMLButtonElement;

  expect(chip.disabled).toBe(true);
  expect(chip.textContent).toContain("needs API key");
});

it("hides a paid-only card when Free only is ticked", async () => {
  const api = fakeApi(
    [siteInfo("A")],
    onePage([result("A", "1"), result("A", "2", { free: false })]),
  );
  await renderAndSearch(api);
  await screen.findByText("Model 2");

  await fireEvent.click(screen.getByRole("checkbox", { name: "Free only" }));

  await waitFor(() => expect(screen.queryByText("Model 2")).toBeNull());
  expect(screen.queryByText("Model 1")).not.toBeNull();
});

it("asks for page 2 when Load more is clicked", async () => {
  const api = fakeApi([siteInfo("A")], () =>
    Promise.resolve({
      results: [result("A", "1")],
      total: null,
      has_more: true,
    }),
  );
  await renderAndSearch(api);

  await fireEvent.click(
    await screen.findByRole("button", { name: "Load more" }),
  );

  await waitFor(() =>
    expect(api.search).toHaveBeenLastCalledWith("A", "benchy", 2),
  );
  expect(api.search).toHaveBeenCalledTimes(2);
});

it("says no sites are enabled, not that there are no results, when every site is disabled", async () => {
  configuration.model_search_disabled_sites = ["A"];
  const api = fakeApi([siteInfo("A")]);

  await renderAndSearch(api);

  expect(await screen.findByText("No sites enabled")).toBeTruthy();
  expect(screen.queryByText("No results")).toBeNull();
});

it("marks only the card of a linked page as In library", async () => {
  const api = fakeApi(
    [siteInfo("A")],
    onePage([result("A", "1"), result("A", "2")]),
  );
  api.getLinkedPages.mockResolvedValue(["https://a.example/1"]);

  await renderAndSearch(api);

  await screen.findByText("In library");
  expect(cardOf("Model 1").textContent).toContain("In library");
  expect(cardOf("Model 2").textContent).not.toContain("In library");
});

it("marks a merged card whose non-primary source is linked", async () => {
  const shared = { title: "Shared Benchy", author: "maker" };
  const api = fakeApi([siteInfo("A"), siteInfo("B")], (site) =>
    Promise.resolve({
      results: [result(site, "1", shared)],
      total: null,
      has_more: false,
    }),
  );
  // A's listing is the card's primary; only B's is in the library.
  api.getLinkedPages.mockImplementation((urls) =>
    Promise.resolve(urls.filter((url) => url === "https://b.example/1")),
  );

  await renderAndSearch(api);

  await screen.findByText("In library");
  expect(screen.getAllByText("Shared Benchy")).toHaveLength(1);
});

it("keeps the results, without a badge, when the library lookup fails", async () => {
  const consoleError = vi.spyOn(console, "error").mockImplementation(() => {});
  const api = fakeApi([siteInfo("A")], onePage([result("A", "1")]));
  const failure = new Error("lookup failed");
  api.getLinkedPages.mockRejectedValue(failure);

  await renderAndSearch(api);

  await waitFor(() =>
    expect(consoleError).toHaveBeenCalledWith(
      "Could not check which results are in the library",
      failure,
    ),
  );
  // The chip counts the site as answered, not failed.
  expect(screen.queryByRole("button", { name: "A name · 1" })).not.toBeNull();
  expect(screen.queryByText("Model 1")).not.toBeNull();
  expect(screen.queryByText("In library")).toBeNull();
  consoleError.mockRestore();
});

it("drops the old linked pages on a new search", async () => {
  const api = fakeApi([siteInfo("A")], onePage([result("A", "1")]));
  api.getLinkedPages.mockResolvedValueOnce(["https://a.example/1"]);
  await renderAndSearch(api);
  await screen.findByText("In library");

  await fireEvent.click(screen.getByRole("button", { name: "Search" }));

  await waitFor(() => expect(api.getLinkedPages).toHaveBeenCalledTimes(2));
  await screen.findByText("Model 1");
  expect(screen.queryByText("In library")).toBeNull();
});

it("asks again when remounted with kept results, showing a link added since", async () => {
  const api = fakeApi([siteInfo("A")], onePage([result("A", "1")]));
  await renderAndSearch(api);
  await screen.findByText("Model 1");
  expect(screen.queryByText("In library")).toBeNull();
  cleanup();
  api.getLinkedPages.mockResolvedValue(["https://a.example/1"]);

  render(ModelSiteSearch, { api });

  expect(await screen.findByText("In library")).toBeTruthy();
  expect(api.getLinkedPages).toHaveBeenLastCalledWith(["https://a.example/1"]);
  expect(api.search).toHaveBeenCalledTimes(1);
});
