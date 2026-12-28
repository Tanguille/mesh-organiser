import {
  HttpMethod,
  type IServerRequestApi,
} from "../shared/server_request_api";
import type { IUserLoginApi, IUserLogoutApi } from "../shared/user_api";

export class WebUserLoginApi implements IUserLoginApi, IUserLogoutApi {
  private requestApi: IServerRequestApi;

  constructor(requestApi: IServerRequestApi) {
    this.requestApi = requestApi;
  }

  async loginUser(email: string, password: string): Promise<void> {
    await this.requestApi.request<void>("/login/password", HttpMethod.POST, {
      email: email,
      password: password,
    });
  }

  async isOidcEnabled(): Promise<boolean> {
    const methods = await this.requestApi.request<{ oidc: boolean }>(
      "/login/methods",
      HttpMethod.GET,
    );

    return methods.oidc;
  }

  async logoutCurrentUser(): Promise<void> {
    await this.requestApi.request<void>("/logout", HttpMethod.POST);
  }
}
