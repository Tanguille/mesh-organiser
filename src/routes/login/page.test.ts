// @vitest-environment jsdom
/**
 * Behaviour tests for the login page: it offers single sign-on only when the
 * server says it has it, explains the `?error=` code the server's OpenID
 * Connect callback redirects with, and keeps the password form working
 * whatever the server answers.
 */

import { fireEvent, render, screen } from "@testing-library/svelte";
import {
  afterEach,
  beforeEach,
  describe,
  expect,
  it,
  onTestFinished,
  vi,
} from "vitest";
import { getContainer, resetContainer } from "#lib/api/dependency_injection";
import { IUserApi, IUserLoginApi } from "#lib/api/shared/user_api";
import Page from "./+page.svelte";

const goto = vi.hoisted(() => vi.fn());
const toastError = vi.hoisted(() => vi.fn());
const page = vi.hoisted(() => ({ url: new URL("http://localhost/login") }));

vi.mock("$app/navigation", () => ({ goto }));
vi.mock("$app/paths", () => ({ resolve: (path: string) => `/base${path}` }));
vi.mock("$app/state", () => ({ page }));
vi.mock("svelte-sonner", () => ({ toast: { error: toastError } }));

const ssoLinkQuery = { name: "Sign in with SSO" };
const incompleteMessage = "Please enter both an email and password.";
const failureMessage =
  "Login failed. Please check your credentials and try again.";

function provideApis({
  isAuthenticated = false,
  isOidcEnabled = async () => false,
}: {
  isAuthenticated?: boolean;
  isOidcEnabled?: () => Promise<boolean>;
} = {}) {
  const userApi = { isAuthenticated: vi.fn(async () => isAuthenticated) };
  const loginApi = {
    loginUser: vi.fn(async () => {}),
    isOidcEnabled: vi.fn(isOidcEnabled),
  };
  getContainer().addSingleton(IUserApi, userApi);
  getContainer().addSingleton(IUserLoginApi, loginApi);

  return loginApi;
}

async function fillCredentials(email: string, password: string) {
  await fireEvent.input(screen.getByLabelText("Email"), {
    target: { value: email },
  });
  await fireEvent.input(screen.getByLabelText("Password"), {
    target: { value: password },
  });
}

async function submitPassword() {
  await fillCredentials("alice@example.test", "test-password");
  await fireEvent.click(screen.getByRole("button", { name: "Login" }));
}

// Lets the page finish its startup, so that an absent link is a decision and
// not a request still under way.
async function settle() {
  await new Promise((resolve) => setTimeout(resolve));
}

describe("login +page", () => {
  beforeEach(() => {
    // jsdom cannot navigate; a plain object records where the page goes.
    vi.stubGlobal("location", { href: "http://localhost/login" });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    resetContainer();
    goto.mockReset();
    toastError.mockReset();
    page.url = new URL("http://localhost/login");
  });

  it("links to the server's sign-in route, outside the client router, when single sign-on is enabled", async () => {
    provideApis({ isOidcEnabled: async () => true });

    render(Page);

    const link = await screen.findByRole("link", ssoLinkQuery);
    expect(link.getAttribute("href")).toBe("/base/api/v1/login/oidc");
    // The only two values SvelteKit reads as on.
    expect(["", "true"]).toContain(link.getAttribute("data-sveltekit-reload"));
  });

  it.each([
    ["is disabled", async () => false],
    [
      "cannot be asked about",
      async () => {
        throw new Error("offline");
      },
    ],
  ])(
    "offers no link when single sign-on %s",
    async (_name, isOidcEnabled: () => Promise<boolean>) => {
      // The layout shows an error toast for every rejection nobody handles.
      const onUnhandledRejection = vi.fn();
      process.on("unhandledRejection", onUnhandledRejection);
      onTestFinished(() => {
        process.off("unhandledRejection", onUnhandledRejection);
      });
      const loginApi = provideApis({ isOidcEnabled });

      render(Page);

      await vi.waitFor(() =>
        expect(loginApi.isOidcEnabled).toHaveBeenCalledTimes(1),
      );
      await settle();
      expect(screen.queryByRole("link", ssoLinkQuery)).toBeNull();
      expect(onUnhandledRejection).not.toHaveBeenCalled();
    },
  );

  it.each([
    ["is enabled", async () => true],
    ["is disabled", async () => false],
    [
      "cannot be asked about",
      async () => {
        throw new Error("offline");
      },
    ],
    ["has not been answered for yet", () => new Promise<boolean>(() => {})],
  ])(
    "signs in with a password when single sign-on %s",
    async (_name, isOidcEnabled: () => Promise<boolean>) => {
      const loginApi = provideApis({ isOidcEnabled });
      render(Page);
      await vi.waitFor(() =>
        expect(loginApi.isOidcEnabled).toHaveBeenCalledTimes(1),
      );
      await settle();

      await submitPassword();

      expect(loginApi.loginUser).toHaveBeenCalledExactlyOnceWith(
        "alice@example.test",
        "test-password",
      );
      await vi.waitFor(() => expect(location.href).toBe("/base/"));
      expect(toastError).not.toHaveBeenCalled();
    },
  );

  it("reports a refused password and stays on the page", async () => {
    const loginApi = provideApis();
    loginApi.loginUser.mockRejectedValueOnce(new Error("unauthorized"));
    render(Page);

    await submitPassword();

    await vi.waitFor(() =>
      expect(toastError).toHaveBeenCalledExactlyOnceWith(failureMessage),
    );
    expect(location.href).toBe("http://localhost/login");
  });

  it.each([
    ["email", "", "test-password"],
    ["password", "alice@example.test", ""],
  ])(
    "asks for both fields without a request when the %s is empty",
    async (_name, email, password) => {
      const loginApi = provideApis();
      render(Page);

      await fillCredentials(email, password);
      await fireEvent.click(screen.getByRole("button", { name: "Login" }));

      expect(toastError).toHaveBeenCalledExactlyOnceWith(incompleteMessage);
      expect(loginApi.loginUser).not.toHaveBeenCalled();
    },
  );

  // Each pattern is what the visitor has to learn from that code, and matches
  // none of the other two texts.
  it.each([
    ["oidc_no_account", /matches no account/i],
    ["oidc_denied", /not allowed/i],
    ["oidc_failed", /sign-in failed/i],
  ])("explains %s in an alert", (code, text) => {
    page.url = new URL(`http://localhost/login?error=${code}`);
    provideApis();

    render(Page);

    expect(screen.getByRole("alert").textContent).toMatch(text);
  });

  it.each([
    ["no code", ""],
    ["an empty code", "?error="],
    ["an unknown code", "?error=oidc_unheard_of"],
    ["an Object.prototype member", "?error=constructor"],
    ["a known code in another case", "?error=OIDC_DENIED"],
    ["a known code under another name", "?reason=oidc_denied"],
  ])("shows no alert for %s", (_name, query) => {
    page.url = new URL(`http://localhost/login${query}`);
    provideApis();

    render(Page);

    expect(screen.getByLabelText("Email")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("offers single sign-on again next to the reason it was refused", async () => {
    page.url = new URL("http://localhost/login?error=oidc_failed");
    provideApis({ isOidcEnabled: async () => true });

    render(Page);

    expect(await screen.findByRole("link", ssoLinkQuery)).toBeTruthy();
    expect(screen.getByRole("alert")).toBeTruthy();
  });

  it("sends an authenticated visitor to the home page without asking for the sign-in methods", async () => {
    const loginApi = provideApis({ isAuthenticated: true });

    render(Page);

    await vi.waitFor(() =>
      expect(goto).toHaveBeenCalledExactlyOnceWith("/base/"),
    );
    await settle();
    expect(loginApi.isOidcEnabled).not.toHaveBeenCalled();
  });

  it("keeps a visitor who is not authenticated on the login page", async () => {
    const loginApi = provideApis();

    render(Page);

    await vi.waitFor(() =>
      expect(loginApi.isOidcEnabled).toHaveBeenCalledTimes(1),
    );
    await settle();
    expect(goto).not.toHaveBeenCalled();
  });
});
