/**
 * Tests for TauriModelSearchApi: the Tauri command names and argument objects
 * it sends, and that an import hands the downloaded directory to the existing
 * TauriImportApi.importRemoteFiles path (and does not when the download fails).
 */

import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ModelSearchResult } from "../shared/model_search_api";
import { TauriModelSearchApi } from "./model_search";
import type { TauriImportApi } from "./tauri_import";

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  importRemoteFiles: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));

const result: ModelSearchResult = {
  site: "Printables",
  id: "12345",
  title: "3D Benchy",
  author: "Prusa Research",
  thumbnail_url: null,
  page_url: "https://www.printables.com/model/12345-3d-benchy",
  license: null,
  free: true,
  tags: ["boat", "calibration"],
  direct_import: true,
};

function createApi(): TauriModelSearchApi {
  const importApi = {
    importRemoteFiles: mocks.importRemoteFiles,
  } as unknown as TauriImportApi;

  return new TauriModelSearchApi(importApi);
}

beforeEach(() => {
  mocks.invoke.mockReset();
  mocks.importRemoteFiles.mockReset();
  mocks.importRemoteFiles.mockResolvedValue(undefined);
});

describe("TauriModelSearchApi", () => {
  it("searches one site through search_model_site", async () => {
    const page = { results: [], total: 0, has_more: false };
    mocks.invoke.mockResolvedValue(page);

    await expect(createApi().search("Printables", "benchy", 2)).resolves.toBe(
      page,
    );

    expect(mocks.invoke).toHaveBeenCalledWith("search_model_site", {
      site: "Printables",
      text: "benchy",
      page: 2,
    });
  });

  it("looks up linked pages through get_linked_pages", async () => {
    mocks.invoke.mockResolvedValue([result.page_url]);

    await expect(
      createApi().getLinkedPages([result.page_url]),
    ).resolves.toEqual([result.page_url]);

    expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith("get_linked_pages", {
      urls: [result.page_url],
    });
  });

  it("downloads a result and imports the downloaded directory with its link and tags", async () => {
    mocks.invoke.mockResolvedValue({
      path: "/tmp/download/3D Benchy",
      source_uri: null,
    });

    await createApi().importResult(result);

    expect(mocks.invoke).toHaveBeenCalledWith("download_search_result", {
      site: "Printables",
      id: "12345",
      title: "3D Benchy",
    });
    expect(mocks.importRemoteFiles).toHaveBeenCalledWith(
      ["/tmp/download/3D Benchy"],
      true,
      "https://www.printables.com/model/12345-3d-benchy",
      ["boat", "calibration"],
    );
  });

  it("rejects and imports nothing when the download fails", async () => {
    mocks.invoke.mockRejectedValue(new Error("download failed"));

    await expect(createApi().importResult(result)).rejects.toThrow(
      "download failed",
    );

    expect(mocks.importRemoteFiles).not.toHaveBeenCalled();
  });
});
