import { invoke } from "@tauri-apps/api/core";
import type {
  IModelSearchApi,
  ModelSearchPage,
  ModelSearchResult,
  ModelSiteInfo,
} from "../shared/model_search_api";
import type { DownloadResult, TauriImportApi } from "./tauri_import";

export class TauriModelSearchApi implements IModelSearchApi {
  protected importApi: TauriImportApi;

  constructor(importApi: TauriImportApi) {
    this.importApi = importApi;
  }

  async getSites(): Promise<ModelSiteInfo[]> {
    return await invoke("get_model_search_sites");
  }

  async search(
    site: string,
    text: string,
    page: number,
  ): Promise<ModelSearchPage> {
    return await invoke("search_model_site", { site, text, page });
  }

  async getLinkedPages(urls: string[]): Promise<string[]> {
    return await invoke("get_linked_pages", { urls });
  }

  async importResult(result: ModelSearchResult): Promise<void> {
    const download = await invoke<DownloadResult>("download_search_result", {
      site: result.site,
      id: result.id,
      title: result.title,
    });
    // Not awaited, like a deep-link import: the import page shows the
    // progress. An online account's TauriWebImportApi override uploads instead.
    void this.importApi.importRemoteFiles(
      [download.path],
      true,
      result.page_url,
      result.tags,
    );
  }
}
