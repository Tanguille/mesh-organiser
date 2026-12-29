import {
  mergeSearchResults,
  toCard,
  type IModelSearchApi,
  type MergedSearchResult,
  type ModelSearchResult,
  type ModelSiteInfo,
} from "#lib/api/shared/model_search_api";
import { configuration } from "#lib/configuration.svelte";
import { isCommandError } from "#lib/utils";

export interface SiteStatus {
  state: "idle" | "loading" | "done" | "failed";
  page: number;
  hasMore: boolean;
  total: number | null;
  error: string | null;
}

// Module state, not component state: `importRemoteFiles` switches the import
// page to its progress view, which unmounts the search; this brings the
// results back when the user returns. Sites are keyed by `ModelSiteInfo.site`.
export const modelSearch = $state({
  sites: [] as ModelSiteInfo[],
  text: "",
  submittedText: "",
  freeOnly: false,
  resultsBySite: {} as Record<string, ModelSearchResult[]>,
  statusBySite: {} as Partial<Record<string, SiteStatus>>,
  /** Result pages that are already the link of a model in the library. */
  linkedPages: [] as string[],
});

// Bumped by every new search and by clearing, so a response that arrives
// after either belongs to an older search and is dropped.
let searchGeneration = 0;

/** The message shown for a failed search or import: the backend's inner message for a command error. */
export function searchErrorMessage(error: unknown): string {
  if (isCommandError(error)) {
    return error.error_inner_message;
  }

  return error instanceof Error ? error.message : String(error);
}

export function enabledSites(): ModelSiteInfo[] {
  return modelSearch.sites.filter(
    (site) =>
      site.usable &&
      !configuration.model_search_disabled_sites.includes(site.site),
  );
}

export async function loadSites(api: IModelSearchApi): Promise<void> {
  modelSearch.sites = await api.getSites();
}

// Never rejects: the badge is a hint, so a failed lookup only leaves it out.
async function markLinkedPages(
  api: IModelSearchApi,
  results: ModelSearchResult[],
): Promise<void> {
  if (results.length === 0) {
    return;
  }

  const generation = searchGeneration;
  try {
    const linked = await api.getLinkedPages(
      results.map((result) => result.page_url),
    );
    if (generation === searchGeneration) {
      modelSearch.linkedPages = [...modelSearch.linkedPages, ...linked];
    }
  } catch (e) {
    console.error("Could not check which results are in the library", e);
  }
}

/** Asks again for the results on screen, which an import since the search may have changed. */
export async function refreshLinkedPages(api: IModelSearchApi): Promise<void> {
  modelSearch.linkedPages = [];
  await markLinkedPages(api, Object.values(modelSearch.resultsBySite).flat());
}

// Never rejects: a failure becomes the site's status.
async function fetchPage(
  api: IModelSearchApi,
  site: string,
  page: number,
): Promise<void> {
  const generation = searchGeneration;
  modelSearch.statusBySite[site] = {
    ...(modelSearch.statusBySite[site] ?? {
      page: 0,
      hasMore: false,
      total: null,
    }),
    state: "loading",
    error: null,
  };

  try {
    const result = await api.search(site, modelSearch.submittedText, page);
    if (generation !== searchGeneration) {
      return;
    }
    // An offset-paged site can return a result again on the next page when its
    // index shifts; the card grid is keyed by site and id, so drop repeats.
    const existing = modelSearch.resultsBySite[site] ?? [];
    const seen = new Set(existing.map((entry) => entry.id));
    const fresh = result.results.filter((entry) => {
      if (seen.has(entry.id)) {
        return false;
      }
      seen.add(entry.id);

      return true;
    });
    modelSearch.resultsBySite[site] = [...existing, ...fresh];
    void markLinkedPages(api, fresh);
    modelSearch.statusBySite[site] = {
      state: "done",
      page,
      hasMore: result.has_more,
      total: result.total,
      error: null,
    };
  } catch (e) {
    if (generation !== searchGeneration) {
      return;
    }
    modelSearch.statusBySite[site] = {
      ...modelSearch.statusBySite[site],
      state: "failed",
      error: searchErrorMessage(e),
    };
  }
}

/** Queries every enabled site in parallel; resolves once all of them have answered. */
export async function runSearch(api: IModelSearchApi): Promise<void> {
  const text = modelSearch.text.trim();
  if (!text) {
    clearSearch();
    return;
  }

  searchGeneration++;
  modelSearch.submittedText = text;
  modelSearch.resultsBySite = {};
  modelSearch.statusBySite = {};
  modelSearch.linkedPages = [];
  await Promise.all(enabledSites().map((site) => fetchPage(api, site.site, 1)));
}

export async function loadMore(api: IModelSearchApi): Promise<void> {
  const nextPages = enabledSites().flatMap((site) => {
    const status = modelSearch.statusBySite[site.site];
    if (!status?.hasMore) {
      return [];
    }
    // A site that failed on a later page is retried, so Load more is never a dead control; a
    // page-1 failure has `page: 0` and no results to show with it.
    if (
      status.state !== "done" &&
      !(status.state === "failed" && status.page > 0)
    ) {
      return [];
    }

    return [{ site: site.site, page: status.page + 1 }];
  });
  await Promise.all(
    nextPages.map(({ site, page }) => fetchPage(api, site, page)),
  );
}

/**
 * Turns a site off or on. `src/routes/+layout.svelte` saves the configuration
 * after any change, so assigning a new array is all the saving needed. A site
 * turned on during a search that never queried it is queried now.
 */
export async function toggleSite(
  api: IModelSearchApi,
  site: string,
): Promise<void> {
  const disabled = configuration.model_search_disabled_sites;
  if (!disabled.includes(site)) {
    configuration.model_search_disabled_sites = [...disabled, site];
    return;
  }

  configuration.model_search_disabled_sites = disabled.filter(
    (other) => other !== site,
  );
  const searchedYet = modelSearch.statusBySite[site] !== undefined;
  const enabled = enabledSites().some((info) => info.site === site);
  if (modelSearch.submittedText && !searchedYet && enabled) {
    await fetchPage(api, site, 1);
  }
}

export function clearSearch(): void {
  searchGeneration++;
  modelSearch.text = "";
  modelSearch.submittedText = "";
  modelSearch.resultsBySite = {};
  modelSearch.statusBySite = {};
  modelSearch.linkedPages = [];
}

/** The cards to show: enabled sites only, in `sites` order, narrowed to free sources when `freeOnly` is on. */
export function visibleResults(): MergedSearchResult[] {
  const resultsBySite = Object.fromEntries(
    enabledSites().map((site) => [
      site.site,
      modelSearch.resultsBySite[site.site] ?? [],
    ]),
  );
  const cards = mergeSearchResults(
    resultsBySite,
    modelSearch.sites.map((site) => site.site),
  );
  if (!modelSearch.freeOnly) {
    return cards;
  }

  return cards.flatMap((card) => {
    const sources = card.sources.filter((source) => source.free);
    if (sources.length === 0) {
      return [];
    }

    return [toCard(sources)];
  });
}
