import { expect, it, vi } from "vitest";
import {
  HttpMethod,
  type IServerRequestApi,
} from "../shared/server_request_api";
import { WebUserLoginApi } from "./login";

it("sends credentials when logging in with a password", async () => {
  const request = vi.fn().mockResolvedValue(undefined);
  const api = new WebUserLoginApi({ request } as unknown as IServerRequestApi);
  await api.loginUser("alice@example.test", "test-password");
  expect(request).toHaveBeenCalledExactlyOnceWith(
    "/login/password",
    HttpMethod.POST,
    {
      email: "alice@example.test",
      password: "test-password",
    },
  );
});

it.each([true, false])(
  "asks the server for its sign-in methods and reports oidc %s",
  async (oidc) => {
    const request = vi.fn().mockResolvedValue({ oidc });
    const api = new WebUserLoginApi({
      request,
    } as unknown as IServerRequestApi);

    const isEnabled = await api.isOidcEnabled();

    expect(isEnabled).toBe(oidc);
    expect(request).toHaveBeenCalledExactlyOnceWith(
      "/login/methods",
      HttpMethod.GET,
    );
  },
);
