// @vitest-environment jsdom
/**
 * Behaviour tests for the root layout's startup redirect: a visitor who is not
 * authenticated goes to the login page, unless already there, as going again
 * would drop the `?error=` code from the query. Only the platform setup and the
 * router are replaced; the layout and what it renders are real.
 */

import { render, screen } from "@testing-library/svelte";
import { createRawSnippet } from "svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import { getContainer, resetContainer } from "#lib/api/dependency_injection";
import { IUserApi } from "#lib/api/shared/user_api";
import { configurationMeta } from "#lib/configuration.svelte";
import Layout from "./+layout.svelte";

const goto = vi.hoisted(() => vi.fn());
const page = vi.hoisted(() => ({ url: new URL("http://localhost/") }));

vi.mock("$app/navigation", () => ({ goto }));
vi.mock("$app/paths", () => ({ resolve: (path: string) => `/base${path}` }));
vi.mock("$app/state", () => ({ page }));
vi.mock("#lib/api/api", () => ({ initApi: vi.fn(async () => {}) }));

const children = createRawSnippet(() => ({
  render: () => "<span>Page content</span>",
}));

// The layout renders its page only after the redirect has been decided.
async function renderUntilStarted(path: string, isAuthenticated: boolean) {
  page.url = new URL(path, "http://localhost");
  getContainer().addSingleton(IUserApi, {
    isAuthenticated: vi.fn(async () => isAuthenticated),
  });

  render(Layout, { children });

  await screen.findByText("Page content");
}

describe("root +layout login redirect", () => {
  afterEach(() => {
    resetContainer();
    goto.mockReset();
    configurationMeta.configurationLoaded = false;
  });

  it.each(["/base/login", "/base/login?error=oidc_denied"])(
    "leaves a visitor who is not authenticated on %s",
    async (path) => {
      await renderUntilStarted(path, false);

      expect(goto).not.toHaveBeenCalled();
    },
  );

  it.each(["/base/", "/base/model/7"])(
    "sends a visitor who is not authenticated from %s to the login page",
    async (path) => {
      await renderUntilStarted(path, false);

      expect(goto).toHaveBeenCalledExactlyOnceWith("/base/login");
    },
  );

  it("leaves an authenticated visitor where they are", async () => {
    await renderUntilStarted("/base/model/7", true);

    expect(goto).not.toHaveBeenCalled();
  });
});
