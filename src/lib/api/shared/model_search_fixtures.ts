/** Test factories for the model search types, shared by the search test suites. */

import type { ModelSearchResult, ModelSiteInfo } from "./model_search_api";

export function siteInfo(site: string, usable = true): ModelSiteInfo {
  return {
    site,
    name: `${site} name`,
    home_url: `https://${site.toLowerCase()}.example`,
    credential_url: null,
    usable,
    direct_import: true,
  };
}

export function result(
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
