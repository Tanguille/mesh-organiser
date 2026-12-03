// @vitest-environment jsdom
/**
 * Behaviour tests for the import page. A file or folder dialog that rejects
 * must re-enable both desktop buttons; the error itself still escapes to the
 * layout's unhandled-rejection toast. A finished import with no models, or
 * whose groups fail to load, shows a message instead of spinning forever.
 * While idle, the model site search sits above the import cards when its api
 * is registered, and an active search replaces the cards with its results.
 */

import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { getContainer, resetContainer } from "#lib/api/dependency_injection";
import { IGroupApi } from "#lib/api/shared/group_api";
import { IModelSearchApi } from "#lib/api/shared/model_search_api";
import {
  ImportStatus,
  ITauriImportApi,
} from "#lib/api/shared/tauri_import_api";
import { configuration } from "#lib/configuration.svelte";
import { importState, resetImportState } from "#lib/import.svelte";
import { clearSearch, modelSearch } from "#lib/model_search.svelte";
import Page from "./+page.svelte";

vi.hoisted(() => {
  // jsdom has no matchMedia; svelte/reactivity touches it at import time.
  window.matchMedia ??= (query: string) =>
    ({
      matches: false,
      media: query,
      addEventListener: () => {},
      removeEventListener: () => {},
    }) as unknown as MediaQueryList;
});

vi.mock("$app/navigation", () => ({ goto: vi.fn() }));
vi.mock("$app/paths", () => ({ resolve: (path: string) => path }));
vi.mock("$app/state", () => ({ page: { url: new URL("http://localhost/") } }));
// Threlte needs WebGL, which jsdom lacks; these tests never open a model preview.
vi.mock("#lib/components/view/three-d-canvas.svelte", () => ({
  default: () => {},
}));

function importButton(name: string) {
  return screen.getByRole("button", { name }) as HTMLButtonElement;
}

describe("import +page", () => {
  beforeEach(() => {
    vi.spyOn(console, "log").mockImplementation(() => {});
  });

  afterEach(() => {
    resetImportState();
    resetContainer();
    vi.restoreAllMocks();
  });

  it("shows a message for a finished import without models, skipping the group fetch", async () => {
    const groupApi = { getGroups: vi.fn().mockResolvedValue([]) };
    getContainer().addSingleton(IGroupApi, groupApi);
    Object.assign(importState, {
      status: ImportStatus.Finished,
      imported_models: [],
    });

    render(Page);

    expect(await screen.findByText("No models were imported.")).toBeTruthy();
    // An empty import needs no request.
    expect(groupApi.getGroups).not.toHaveBeenCalled();
  });

  it("shows an error when the imported groups fail to load", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const groupApi = {
      getGroups: vi.fn().mockRejectedValue(new Error("offline")),
    };
    getContainer().addSingleton(IGroupApi, groupApi);
    Object.assign(importState, {
      status: ImportStatus.Finished,
      imported_models: [{ group_id: null, group_name: null, model_ids: [1] }],
    });

    render(Page);

    expect(
      await screen.findByText("Could not load the imported models."),
    ).toBeTruthy();
    // Writing the load status must not re-run the effect into another load.
    expect(groupApi.getGroups).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["Import File", "openFilesForImporting"],
    ["Import Folder", "openFolderForImporting"],
  ] as const)(
    "re-enables the import buttons when %s rejects",
    async (buttonName, method) => {
      const failure = new Error("dialog failed");
      const tauriImportApi = {
        openFilesForImporting: vi.fn().mockResolvedValue(undefined),
        openFolderForImporting: vi.fn().mockResolvedValue(undefined),
      };
      tauriImportApi[method].mockRejectedValueOnce(failure);
      const container = getContainer();
      container.addSingleton(IGroupApi, {});
      container.addSingleton(ITauriImportApi, tauriImportApi);

      // The click handler's rejection is unhandled by design, so swap
      // vitest's listener for one that records it.
      const vitestListeners = process.listeners("unhandledRejection");
      const unhandledRejection = vi.fn();
      process.removeAllListeners("unhandledRejection");
      process.on("unhandledRejection", unhandledRejection);

      try {
        render(Page);
        await fireEvent.click(importButton(buttonName));
        await waitFor(() =>
          expect(unhandledRejection).toHaveBeenCalledWith(
            failure,
            expect.anything(),
          ),
        );

        expect(importButton("Import File").disabled).toBe(false);
        expect(importButton("Import Folder").disabled).toBe(false);
      } finally {
        process.removeAllListeners("unhandledRejection");
        vitestListeners.forEach((listener) =>
          process.on("unhandledRejection", listener),
        );
      }
    },
  );

  describe("model site search", () => {
    const site = {
      site: "A",
      name: "Site A",
      home_url: "https://a.example",
      credential_url: null,
      usable: true,
      direct_import: true,
    };
    const searchResult = {
      site: "A",
      id: "1",
      title: "Searched Benchy",
      author: "maker",
      thumbnail_url: null,
      page_url: "https://a.example/1",
      license: null,
      free: true,
      tags: [],
      direct_import: true,
    };

    function registerApis(withModelSearch: boolean) {
      const container = getContainer();
      container.addSingleton(IGroupApi, {});
      container.addSingleton(ITauriImportApi, {
        openFilesForImporting: vi.fn(),
        openFolderForImporting: vi.fn(),
      });
      if (withModelSearch) {
        container.addSingleton(IModelSearchApi, {
          getSites: vi.fn().mockResolvedValue([site]),
          search: vi.fn().mockResolvedValue({
            results: [searchResult],
            total: 1,
            has_more: false,
          }),
          importResult: vi.fn(),
        });
      }
    }

    beforeEach(() => {
      configuration.model_search_disabled_sites = [];
    });

    afterEach(() => {
      clearSearch();
      modelSearch.sites = [];
    });

    it("shows the search box above the import cards while idle", async () => {
      registerApis(true);

      render(Page);

      expect(await screen.findByLabelText("Search model sites")).toBeTruthy();
      expect(importButton("Import File")).toBeTruthy();
    });

    it("replaces the import cards with the results during a search", async () => {
      registerApis(true);
      render(Page);
      await screen.findByRole("button", { name: /Site A/ });

      await fireEvent.input(screen.getByLabelText("Search model sites"), {
        target: { value: "benchy" },
      });
      await fireEvent.click(screen.getByRole("button", { name: "Search" }));

      expect(await screen.findByText("Searched Benchy")).toBeTruthy();
      expect(screen.queryByRole("button", { name: "Import File" })).toBeNull();
    });

    it("shows no search box without a model search api", () => {
      registerApis(false);

      render(Page);

      expect(screen.queryByLabelText("Search model sites")).toBeNull();
      expect(importButton("Import File")).toBeTruthy();
    });
  });
});
