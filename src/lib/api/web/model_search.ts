import { importState, resetImportState } from "#lib/import.svelte";
import { updateSidebarState } from "#lib/sidebar_data.svelte";
import type {
  IModelSearchApi,
  ModelSearchPage,
  ModelSearchResult,
  ModelSiteInfo,
} from "../shared/model_search_api";
import {
  HttpMethod,
  type IServerRequestApi,
} from "../shared/server_request_api";
import {
  ImportStatus,
  type ImportedModelsSet,
} from "../shared/tauri_import_api";

/** Asks the server's library, which the web build and an online account share. */
export async function requestLinkedPages(
  requestApi: IServerRequestApi,
  urls: string[],
): Promise<string[]> {
  return await requestApi.request<string[]>(
    "/model_search/linked",
    HttpMethod.POST,
    { urls },
  );
}

export class WebModelSearchApi implements IModelSearchApi {
  private requestApi: IServerRequestApi;

  constructor(requestApi: IServerRequestApi) {
    this.requestApi = requestApi;
  }

  async getSites(): Promise<ModelSiteInfo[]> {
    return await this.requestApi.request<ModelSiteInfo[]>(
      "/model_search/sites",
      HttpMethod.GET,
    );
  }

  async search(
    site: string,
    text: string,
    page: number,
  ): Promise<ModelSearchPage> {
    const query = new URLSearchParams({ text, page: String(page) });

    return await this.requestApi.request<ModelSearchPage>(
      `/model_search/${encodeURIComponent(site)}?${query}`,
      HttpMethod.GET,
    );
  }

  async getLinkedPages(urls: string[]): Promise<string[]> {
    return await requestLinkedPages(this.requestApi, urls);
  }

  // The server downloads and imports inside this one request, so the import
  // page shows no per-file progress; mirrors WebImportApi.import otherwise.
  async importResult(result: ModelSearchResult): Promise<void> {
    resetImportState();
    importState.status = ImportStatus.ProcessingModels;

    try {
      const sets = await this.requestApi.request<ImportedModelsSet[]>(
        `/model_search/${encodeURIComponent(result.site)}/import`,
        HttpMethod.POST,
        {
          id: result.id,
          title: result.title,
          page_url: result.page_url,
          tags: result.tags,
        },
      );
      const modelCount = sets.reduce(
        (count, set) => count + set.model_ids.length,
        0,
      );
      importState.imported_models = sets;
      importState.imported_models_count = modelCount;
      importState.model_count = modelCount;
      importState.finished_thumbnails_count = modelCount;
      await updateSidebarState();
      importState.status = ImportStatus.Finished;
    } catch (e) {
      importState.status = ImportStatus.Failure;
      importState.failure_reason = e instanceof Error ? e.message : String(e);
      throw e;
    }
  }
}
