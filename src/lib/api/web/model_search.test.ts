/**
 * Tests for WebModelSearchApi: the requests `search` and `getLinkedPages` send
 * to the web server's /model_search routes, and the shared importState
 * `importResult` leaves behind, which the import page renders from.
 */

import { beforeEach, describe, expect, it, vi } from "vitest";
import { importState, resetImportState } from "#lib/import.svelte";
import type { ModelSearchResult } from "../shared/model_search_api";
import {
  HttpMethod,
  type IServerRequestApi,
} from "../shared/server_request_api";
import {
  ImportStatus,
  type ImportedModelsSet,
} from "../shared/tauri_import_api";
import { WebModelSearchApi } from "./model_search";

const mocks = vi.hoisted(() => ({ updateSidebarState: vi.fn() }));

vi.mock("#lib/sidebar_data.svelte", () => ({
  updateSidebarState: mocks.updateSidebarState,
}));
// #lib/import.svelte pulls in SvelteKit's client navigation, which needs a window.
vi.mock("$app/navigation", () => ({ goto: vi.fn() }));
vi.mock("$app/paths", () => ({ resolve: (path: string) => path }));
vi.mock("$app/state", () => ({ page: {} }));

const result: ModelSearchResult = {
  site: "Thingiverse",
  id: "123",
  title: "Benchy",
  author: null,
  thumbnail_url: null,
  page_url: "https://www.thingiverse.com/thing:123",
  license: null,
  free: true,
  tags: ["boat"],
  direct_import: true,
};

function createApi(request: ReturnType<typeof vi.fn>) {
  const requestApi = { request } as unknown as IServerRequestApi;

  return new WebModelSearchApi(requestApi);
}

beforeEach(() => {
  resetImportState();
  mocks.updateSidebarState.mockReset();
});

describe("WebModelSearchApi", () => {
  it("search GETs the site's route with the text and page as an encoded query", async () => {
    const request = vi
      .fn()
      .mockResolvedValue({ results: [], total: 0, has_more: false });
    const api = createApi(request);

    await api.search("Thingiverse", "a b", 2);

    expect(request.mock.calls).toEqual([
      ["/model_search/Thingiverse?text=a+b&page=2", HttpMethod.GET],
    ]);
  });

  it("getLinkedPages POSTs the urls and returns the server's linked ones", async () => {
    const request = vi.fn().mockResolvedValue([result.page_url]);
    const api = createApi(request);
    const urls = [result.page_url, "https://www.thingiverse.com/thing:456"];

    await expect(api.getLinkedPages(urls)).resolves.toEqual([result.page_url]);

    expect(request.mock.calls).toEqual([
      ["/model_search/linked", HttpMethod.POST, { urls }],
    ]);
  });

  it("importResult success finishes the import with the server's sets", async () => {
    const sets: ImportedModelsSet[] = [
      { group_id: 7, group_name: "Benchy", model_ids: [1, 2] },
    ];
    const request = vi.fn().mockResolvedValue(sets);
    const api = createApi(request);

    await api.importResult(result);

    expect(importState.status).toBe(ImportStatus.Finished);
    expect(importState.imported_models).toEqual(sets);
  });

  it("importResult failure sets Failure and rejects", async () => {
    const request = vi.fn().mockRejectedValue(new Error("download failed"));
    const api = createApi(request);

    await expect(api.importResult(result)).rejects.toThrow("download failed");

    expect(importState.status).toBe(ImportStatus.Failure);
  });
});
