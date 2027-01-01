import type { IServerRequestApi } from "../shared/server_request_api";
import { TauriModelSearchApi } from "../tauri/model_search";
import type { TauriImportApi } from "../tauri/tauri_import";
import { requestLinkedPages } from "../web/model_search";

/** Searches and downloads on this machine, but the library is the account's server. */
export class OnlineModelSearchApi extends TauriModelSearchApi {
  private requestApi: IServerRequestApi;

  constructor(importApi: TauriImportApi, requestApi: IServerRequestApi) {
    super(importApi);
    this.requestApi = requestApi;
  }

  override async getLinkedPages(urls: string[]): Promise<string[]> {
    return await requestLinkedPages(this.requestApi, urls);
  }
}
