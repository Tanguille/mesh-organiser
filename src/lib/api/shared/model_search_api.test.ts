/**
 * Tests for mergeSearchResults: round-robin ordering across sites, merging the
 * same model listed on several sites into one card, and the primary-source
 * choice. Also locks the model search defaults in configurationDefault, which
 * must match the Rust defaults so a settings round trip keeps them.
 */

import { describe, expect, it } from "vitest";
import { mergeSearchResults, type ModelSearchResult } from "./model_search_api";
import { configurationDefault } from "./settings_api";

function result(
  site: string,
  id: string,
  overrides: Partial<ModelSearchResult> = {},
): ModelSearchResult {
  return {
    site,
    id,
    title: `Model ${id}`,
    author: `author-${id}`,
    thumbnail_url: null,
    page_url: `https://${site.toLowerCase()}.example/${id}`,
    license: null,
    free: true,
    tags: [],
    direct_import: true,
    ...overrides,
  };
}

const siteOrder = ["Printables", "MakerWorld", "Thingiverse", "Sketchfab"];

describe("mergeSearchResults", () => {
  it("merges the same title and author from two sites into one card with the first site's listing as primary", () => {
    const makerworld = result("MakerWorld", "m1", {
      title: "Benchy",
      author: "Prusa",
    });
    const thingiverse = result("Thingiverse", "t1", {
      title: "Benchy",
      author: "Prusa",
    });

    const cards = mergeSearchResults(
      { MakerWorld: [makerworld], Thingiverse: [thingiverse] },
      siteOrder,
    );

    expect(cards).toEqual([
      { primary: makerworld, sources: [makerworld, thingiverse] },
    ]);
  });

  it("keeps the same title by different authors as two cards", () => {
    const printables = result("Printables", "p1", {
      title: "Benchy",
      author: "Prusa",
    });
    const makerworld = result("MakerWorld", "m1", {
      title: "Benchy",
      author: "Bambu",
    });

    const cards = mergeSearchResults(
      { Printables: [printables], MakerWorld: [makerworld] },
      siteOrder,
    );

    expect(cards).toHaveLength(2);
  });

  it("merges titles and authors that differ only in case, punctuation and separators", () => {
    const printables = result("Printables", "p1", {
      title: "3D Benchy!",
      author: "Prusa Research",
    });
    const makerworld = result("MakerWorld", "m1", {
      title: "3d benchy",
      author: "prusa-research",
    });

    const cards = mergeSearchResults(
      { Printables: [printables], MakerWorld: [makerworld] },
      siteOrder,
    );

    expect(cards).toHaveLength(1);
    expect(cards[0].sources).toEqual([printables, makerworld]);
  });

  it("merges an accented title with its unaccented spelling", () => {
    const printables = result("Printables", "p1", {
      title: "Résumé stand",
      author: "Prusa",
    });
    const makerworld = result("MakerWorld", "m1", {
      title: "Resume stand",
      author: "Prusa",
    });

    const cards = mergeSearchResults(
      { Printables: [printables], MakerWorld: [makerworld] },
      siteOrder,
    );

    expect(cards).toHaveLength(1);
  });

  it("never merges a result without an author", () => {
    const printables = result("Printables", "p1", {
      title: "Benchy",
      author: null,
    });
    const makerworld = result("MakerWorld", "m1", {
      title: "Benchy",
      author: null,
    });

    const cards = mergeSearchResults(
      { Printables: [printables], MakerWorld: [makerworld] },
      siteOrder,
    );

    expect(cards).toHaveLength(2);
  });

  it("keeps two listings from the same site as two cards", () => {
    const first = result("Printables", "p1", {
      title: "Benchy",
      author: "Prusa",
    });
    const second = result("Printables", "p2", {
      title: "Benchy",
      author: "Prusa",
    });

    const cards = mergeSearchResults(
      { Printables: [first, second] },
      siteOrder,
    );

    expect(cards).toEqual([
      { primary: first, sources: [first] },
      { primary: second, sources: [second] },
    ]);
  });

  it("picks the first source with direct import as primary, even when a site earlier in the order has none", () => {
    const printables = result("Printables", "p1", {
      title: "Benchy",
      author: "Prusa",
      direct_import: false,
    });
    const makerworld = result("MakerWorld", "m1", {
      title: "Benchy",
      author: "Prusa",
    });

    const cards = mergeSearchResults(
      { Printables: [printables], MakerWorld: [makerworld] },
      siteOrder,
    );

    expect(cards).toEqual([
      { primary: makerworld, sources: [printables, makerworld] },
    ]);
  });

  it("picks the first source in site order as primary when none has direct import", () => {
    const printables = result("Printables", "p1", {
      title: "Benchy",
      author: "Prusa",
      direct_import: false,
    });
    const makerworld = result("MakerWorld", "m1", {
      title: "Benchy",
      author: "Prusa",
      direct_import: false,
    });

    const otherPrintables = result("Printables", "p0");

    // The MakerWorld listing ranks higher and is walked first, so only the
    // site order of the sources can put the Printables listing first.
    const cards = mergeSearchResults(
      { MakerWorld: [makerworld], Printables: [otherPrintables, printables] },
      siteOrder,
    );

    expect(cards).toHaveLength(2);
    expect(cards[1].primary).toBe(printables);
    expect(cards[1].sources).toEqual([printables, makerworld]);
  });

  it("interleaves the sites round-robin by rank", () => {
    const a1 = result("A", "a1");
    const a2 = result("A", "a2");
    const b1 = result("B", "b1");
    const b2 = result("B", "b2");

    const cards = mergeSearchResults({ A: [a1, a2], B: [b1, b2] }, ["A", "B"]);

    expect(cards.map((card) => card.primary.id)).toEqual([
      "a1",
      "b1",
      "a2",
      "b2",
    ]);
  });

  it("returns identical output whatever the key insertion order", () => {
    const a1 = result("A", "a1", { title: "Benchy", author: "Prusa" });
    const a2 = result("A", "a2");
    const b1 = result("B", "b1");
    const b2 = result("B", "b2", { title: "Benchy", author: "Prusa" });
    const c1 = result("C", "c1");
    const d1 = result("D", "d1");

    const forward = mergeSearchResults(
      { A: [a1, a2], B: [b1, b2], C: [c1], D: [d1] },
      ["A", "B"],
    );
    const reversed = mergeSearchResults(
      { D: [d1], C: [c1], B: [b1, b2], A: [a1, a2] },
      ["A", "B"],
    );

    expect(reversed).toEqual(forward);
  });

  it("puts the results of a site missing from the site order after the known sites", () => {
    const unknown1 = result("Unknown", "u1");
    const unknown2 = result("Unknown", "u2");
    const a1 = result("A", "a1");
    const a2 = result("A", "a2");

    const cards = mergeSearchResults(
      { Unknown: [unknown1, unknown2], A: [a1, a2] },
      ["A"],
    );

    expect(cards.map((card) => card.primary.id)).toEqual([
      "a1",
      "u1",
      "a2",
      "u2",
    ]);
  });
});

describe("configurationDefault", () => {
  it("defaults the model search credentials to empty and disables Sketchfab", () => {
    const configuration = configurationDefault();

    expect(configuration.thingiverse_token).toBe("");
    expect(configuration.myminifactory_api_key).toBe("");
    expect(configuration.cults3d_username).toBe("");
    expect(configuration.cults3d_api_key).toBe("");
    expect(configuration.model_search_disabled_sites).toEqual(["Sketchfab"]);
  });
});
