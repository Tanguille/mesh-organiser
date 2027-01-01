export interface ModelSiteInfo {
  site: string;
  name: string;
  home_url: string;
  credential_url: string | null;
  usable: boolean;
  direct_import: boolean;
}

export interface ModelSearchResult {
  site: string;
  id: string;
  title: string;
  author: string | null;
  thumbnail_url: string | null;
  page_url: string;
  license: string | null;
  free: boolean;
  tags: string[];
  direct_import: boolean;
}

export interface ModelSearchPage {
  results: ModelSearchResult[];
  total: number | null;
  has_more: boolean;
}

/** One card: `sources` holds every site's listing of the model in site order, `primary` is one of them. */
export interface MergedSearchResult {
  primary: ModelSearchResult;
  sources: ModelSearchResult[];
}

export const IModelSearchApi = Symbol("IModelSearchApi");

export interface IModelSearchApi {
  getSites(): Promise<ModelSiteInfo[]>;
  search(site: string, text: string, page: number): Promise<ModelSearchPage>;
  /** Which of the result pages `urls` are already the link of a model in the library. */
  getLinkedPages(urls: string[]): Promise<string[]>;
  /** Downloads and imports `result`; only called for a `direct_import` result. */
  importResult(result: ModelSearchResult): Promise<void>;
}

// Strips accents first, so "résumé" becomes "resume" and not "re sume".
function normaliseText(text: string, separator: string): string {
  return text
    .normalize("NFKD")
    .replace(/\p{M}/gu, "")
    .toLowerCase()
    .replace(/[^\p{L}\p{N}]+/gu, separator)
    .trim();
}

// ponytail: title + author must match exactly after normalising, so an author with a different handle per site is not merged; loosen the author match or compare file hashes after download if cross-posts slip through.
function mergeKey(result: ModelSearchResult): string | null {
  const title = normaliseText(result.title, " ");
  const author = normaliseText(result.author ?? "", "");

  return title && author ? `${title}|${author}` : null;
}

// A site missing from `siteOrder` sorts after the known ones.
function siteRank(site: string, siteOrder: string[]): number {
  const index = siteOrder.indexOf(site);

  return index === -1 ? siteOrder.length : index;
}

/**
 * Interleaves every site's results round-robin by rank (so the order does not
 * depend on which site answered first) and merges listings of the same model
 * on different sites into one card.
 */
export function mergeSearchResults(
  resultsBySite: Record<string, ModelSearchResult[]>,
  siteOrder: string[],
): MergedSearchResult[] {
  // Unknown sites tie on rank, so the site name breaks the tie to keep the
  // output independent of the object's key order.
  const ordered = Object.entries(resultsBySite)
    .flatMap(([site, results]) =>
      results.map((result, index) => ({
        result,
        index,
        site,
        rank: siteRank(site, siteOrder),
      })),
    )
    .sort(
      (left, right) =>
        left.index - right.index ||
        left.rank - right.rank ||
        left.site.localeCompare(right.site),
    );

  const cards: ModelSearchResult[][] = [];
  const openCards = new Map<string, ModelSearchResult[]>();

  for (const { result } of ordered) {
    const key = mergeKey(result);
    const card = key === null ? undefined : openCards.get(key);

    if (card && !card.some((source) => source.site === result.site)) {
      card.push(result);
      continue;
    }

    const newCard = [result];
    cards.push(newCard);
    if (key !== null) {
      openCards.set(key, newCard);
    }
  }

  return cards.map((card) =>
    toCard(
      card.sort(
        (left, right) =>
          siteRank(left.site, siteOrder) - siteRank(right.site, siteOrder),
      ),
    ),
  );
}

/** Builds a card from a non-empty `sources` list; the primary is the first directly importable source, else the first. */
export function toCard(sources: ModelSearchResult[]): MergedSearchResult {
  return {
    primary: sources.find((source) => source.direct_import) ?? sources[0],
    sources,
  };
}
