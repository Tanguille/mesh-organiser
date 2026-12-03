# Multi-Site Model Search Implementation Plan

**Created:** 2026-12-03
**Status:** Approved
**Complexity:** High
**Estimated Chunks:** 9
**Issue:** [#721](https://github.com/Tanguille/mesh-organiser/issues/721)
**Branch:** `feat/multi-site-search`
**Worktree:** `.claude/worktrees/multi-site-search` (created from `origin/main` at `03eee8c5`)

---

## Overview

One search box on the import page queries several model sites at once, shows the results in one
list (thumbnail, title, author, site, licence, link), merges a model that is listed on more than
one site into a single card, and imports a result into the library as a group with its source URL.
Each site is queried by its own backend call, so a site that fails or times out never holds up the
others, and the page shows per site whether it answered.

"Import" means one of two things, depending on what the site allows a third-party client to do:

- **Direct import**: the app downloads the files itself and creates the group (Printables,
  Thingiverse).
- **Open page**: the site only lets a logged-in browser download, so the result opens in the
  existing built-in browser, where the existing download capture imports it (the other eight sites).

---

## Site Support Matrix

Ten sites. Every row is backed by a command run on 2026-12-03 (under "Evidence") or by the site's
own API document. The keyless endpoints answered `200` to a plain client: `curl`'s default user
agent, and no user agent at all for Printables, MakerWorld and Sketchfab.

| #   | Site                    | Search                                                            | Credential                    | Direct import                                                         | Default                |
| --- | ----------------------- | ----------------------------------------------------------------- | ----------------------------- | --------------------------------------------------------------------- | ---------------------- |
| 1   | Printables              | GraphQL `searchPrints2`                                           | none                          | yes: `getDownloadLink` → `files.printables.com`                       | on                     |
| 2   | MakerWorld              | `GET /api/v1/search-service/select/design2`                       | none                          | no: `403 "Please log in to download models."`                         | on                     |
| 3   | Thingiverse             | `GET /search/{term}?type=things`                                  | bearer token (user's own app) | yes: `GET /things/{id}/files` → `direct_url` on `cdn.thingiverse.com` | on when a token is set |
| 4   | MyMiniFactory           | `GET /api/v2/search?q=`                                           | API key (`?key=`)             | no: download URLs are OAuth-only                                      | on when a key is set   |
| 5   | Cults3D                 | GraphQL `creationsSearchBatch`                                    | HTTP Basic (nick + API key)   | no: API is metadata only                                              | on when a key is set   |
| 6   | Creality Cloud          | `POST /api/cxy/smart_search/v1/model`                             | none                          | no: `memberDownload` → `"Invalid Token"`                              | on                     |
| 7   | Nexprint (Elegoo)       | `GET /gateway/api/v1/model-library-server/model-base-info/search` | none                          | no: `fileUrl` is `null` without a login                               | on                     |
| 8   | Makeronline (Anycubic)  | `POST /api/search/model/v2.8`                                     | none                          | no: `get-download-url` → `401`                                        | on                     |
| 9   | VoxelShare (Flashforge) | `POST /api/v3/model/search/models`                                | none                          | no: no file endpoint without a login                                  | on                     |
| 10  | Sketchfab               | `GET /v3/search?type=models`                                      | none                          | no: downloads are glTF/USDZ, which the app cannot import              | off (not a print site) |

The row order is the site order: it decides how results interleave and which source a merged card
prefers.

### Left out, and why

| Site                                                          | Probe result                                                                | Reason                                                    |
| ------------------------------------------------------------- | --------------------------------------------------------------------------- | --------------------------------------------------------- |
| Thangs, Yeggi, STLFinder, CGTrader, Free3D, makerworld.com.cn | `403`/`202` challenge page                                                  | Behind a bot challenge; not worked around                 |
| GrabCAD                                                       | `403` unless the client claims to be a browser                              | Rejects non-browser clients                               |
| Pinshape, YouMagine                                           | HTML only, also with `Accept: application/json`                             | No JSON; scraping HTML is out (Decision 2)                |
| NIH 3D                                                        | Works only through a Next.js server action whose id changes on every deploy | Would break on each of their releases                     |
| Instructables                                                 | `401` without the site's own embedded search key                            | Needs a key that is not ours; not a model repository      |
| 3D Warehouse, Smithsonian 3D                                  | JSON search works                                                           | GLB/SKP only; the app imports STL, 3MF, OBJ, STEP, G-code |
| Wikifactory                                                   | Open GraphQL, but "benchy" returns one hit with no data                     | Index too thin to be useful                               |
| Gambody, Fab365, STLFlix                                      | not probed                                                                  | Paid-only                                                 |

### Evidence

```bash
# 1 Printables: search, file list, download link (all 200, no credential)
curl -sS -X POST https://api.printables.com/graphql/ -H 'content-type: application/json' --data \
 '{"query":"query($q:String!){ result: searchPrints2(query:$q, limit:2, offset:0){ totalCount items { id name slug image { filePath } user { publicUsername handle } license { id name abbreviation } price premium nsfw tags { name } } } }","variables":{"q":"benchy"}}'
# -> {"data":{"result":{"totalCount":3906,"items":[{"id":"3161","name":"3D BENCHY","slug":"3d-benchy","image":{"filePath":"media/prints/3161/images/20206_70fde6a0-6da1-4522-ba46-25f1bece7199/benchy.jpg"},"user":{"publicUsername":"Prusa Research","handle":"Prusa3D"},"license":{"id":"7","name":"Creative Commons — Public Domain","abbreviation":"CC0"},"price":null,"premium":false,"nsfw":false,"tags":[{"name":"boat"},{"name":"test"},{"name":"benchy"},{"name":"testmodel"}]},…
curl -sS -X POST https://api.printables.com/graphql/ -H 'content-type: application/json' --data \
 '{"query":"query($id:ID!){ print(id:$id){ id name stls { id name fileSize } } }","variables":{"id":"3161"}}'
# -> {"data":{"print":{"id":"3161","name":"3D BENCHY","stls":[{"id":"49068","name":"3dbenchy.stl","fileSize":11285384}]}}}
curl -sS -X POST https://api.printables.com/graphql/ -H 'content-type: application/json' --data \
 '{"query":"mutation($id:ID!,$printId:ID!,$fileType:DownloadFileTypeEnum!,$source:DownloadSourceEnum!){ getDownloadLink(id:$id, printId:$printId, fileType:$fileType, source:$source){ ok errors { field messages } output { link } } }","variables":{"id":"49068","printId":"3161","fileType":"stl","source":"model_detail"}}'
# -> {"data":{"getDownloadLink":{"ok":true,"errors":null,"output":{"link":"https://files.printables.com/media/prints/3161/stls/123914_1f1d8ca1-252a-4770-846f-52f1208d193d/3dbenchy.stl"}}}}

# 2 MakerWorld: search works, downloads do not
curl -sS 'https://makerworld.com/api/v1/search-service/select/design2?keyword=dragon&limit=2&offset=20'
# -> {"total":4224,"hits":[{"id":1245872,"title":…,"slug":"mini-articulated-dragon-02","cover":"https://makerworld.bblmw.com/…jpg","license":"Standard Digital File License","designCreator":{"name":"Printzee",…},"tags":[…],"is_point_redeemable":false,…
curl -sS 'https://makerworld.com/api/v1/design-service/instance/3317575/f3mf?type=download'
# -> 403 {"code":1,"error":"Please log in to download models."}

# 3-5 Sites that need a credential (the error body names the scheme)
curl -sS 'https://api.thingiverse.com/search/benchy?type=things&per_page=3'
# -> 401 {"error":"Unauthorized access. No authentication was provided.","code":401,"type":"NO_TOKEN_PROVIDED"}
curl -sS 'https://www.myminifactory.com/api/v2/search?q=benchy&per_page=3&key=xxxx'
# -> 401 {"status":401,"error":"access_denied","error_description":"Invalid API key."}
curl -sS -X POST https://cults3d.com/graphql -H 'content-type: application/json' --data '{"query":"{ __typename }"}'
# -> 401 HTTP Basic: Access denied.

# 6 Creality Cloud
curl -sS -X POST 'https://admin.crealitycloud.com/api/cxy/smart_search/v1/model' -H 'Content-Type: application/json' --data '{"page":2,"pageSize":2,"keyword":"benchy"}'
# -> {"result":{"list":[{"id":"68189091bf737a7e52edcfbf","groupName":"Benchy Glass Shower Towel Hook","urlAlias":"benchy-glass-shower-towel-hook","license":"CC BY-NC-ND","totalPrice":0,"isPay":false,"userInfo":{"nickName":"Valeria Momo Mattia",…},"covers":[{"url":"https://pic2-cdn.creality.com/comp/model/…"}],…}],"count":1000},"code":0,"msg":"success","reqId":"…"}
curl -sS -o /dev/null -w '%{http_code}\n' -L 'https://www.crealitycloud.com/model-detail/benchy-glass-shower-towel-hook'   # -> 200

# 7 Nexprint
curl -sS 'https://www.nexprint.com/gateway/api/v1/model-library-server/model-base-info/search?keyword=benchy&pageNo=2&pageSize=2'
# -> {"code":0,"data":{"pageResult":{"list":[{"id":"1974451356672475136","modelId":"G5169713","modelName":"Original 3D Benchy","authorName":"MaxStudios","coverImgUrl":"https://np.nexprint.com/images/…","licenseType":6,…}],"total":230}},"msg":"","traceId":"…"}
curl -sS -o /dev/null -w '%{http_code}\n' -L 'https://www.nexprint.com/en/models/G5169713'   # -> 200

# 8 Makeronline (page size is fixed at 50 by the site)
curl -sS -X POST 'https://www.makeronline.com/api/search/model/v2.8' -H 'Content-Type: application/json' --data '{"keyword":"benchy","page":2,"print_type":0}'
# -> {"code":0,"message":"Successful operation","data":{"page":{"total":377,"per_page":50,"current_page":2,"last_page":8},"data":[{"mold_id":185790,"title":"Benchy Mimic","user_display_name":"MZ4250","mold_image":"https://cdn-acop.makeronline.com/…","target_url":"https://www.makeronline.com/model/Benchy-Mimic/185790.html","license":6,"is_premium":false,…

# 9 VoxelShare (no total in the response)
curl -sS -X POST 'https://api.voxelshare.com/api/v3/model/search/models' -H 'Content-Type: application/json' --data '{"keyword":"benchy","pageNumber":2,"pageSize":2}'
# -> {"code":0,"msg":"OK","data":{"items":[{"modelId":"9593029","modelName":"BENCHY CHRISTMAS","modelUrl":"https://www.voxelshare.com/models/9593029-benchy-christmas","free":true,"license":"CC BY","source":"Voxelshare","creator":{"nickname":"Daniel Roach",…},"mainImage":{"url":"https://webimage.voxelshare.com/models/…/images/0.webp?…"},…}],…},"timestamp":…}

# 10 Sketchfab: public search, cursor is an offset
curl -sS 'https://api.sketchfab.com/v3/search?type=models&q=benchy&downloadable=true&count=2&cursor=20'
# -> {"cursors":{"next":"22","previous":"18"},"next":"https://api.sketchfab.com/v3/search?…","results":[{"uid":"cb880a54b64342ec984c86e52827790a","name":"AI OpenScan Benchy","user":{"displayName":"OpenScan"},"license":{"label":"CC Attribution"},"viewerUrl":"https://sketchfab.com/3d-models/…","archives":{"glb":…,"gltf":…,"source":…,"usdz":…},…

# Thumbnails hot-link from a foreign origin (each prints 200)
curl -sS -o /dev/null -w '%{http_code}\n' -H 'Referer: http://tauri.localhost/' https://media.printables.com/media/prints/3161/images/20206_70fde6a0-6da1-4522-ba46-25f1bece7199/benchy.jpg
curl -sS -o /dev/null -w '%{http_code}\n' -H 'Referer: http://tauri.localhost/' https://makerworld.bblmw.com/makerworld/model/US2262720d55a8f6/design/2023-10-14_994ac3c06d028.jpg
```

API documents used for the credentialed sites:

- Thingiverse: `https://www.thingiverse.com/swagger/docs/openapi.yaml` (+ `resources/search.yaml`,
  `resources/file.yaml`, `schemas/*.yaml`) and `https://www.thingiverse.com/developers/getting-started`
  (rate limit: 300 requests per 5 minutes; an unapproved app is capped at 10 users).
- MyMiniFactory: `https://myminifactory.github.io/api-documentation/myminifactory-api.yaml`
  (`archive_download_url` and `File.download_url`: "Available ONLY with Oauth connected User. Not with API key.").
- Cults3D: the official docs sit behind a Cloudflare challenge; the query shape comes from the
  Cults developer's gist `https://gist.github.com/sunny/07db54478ac030bd277c19cfe734648b`.
- Sketchfab: `https://docs.sketchfab.com/data-api/v3/swagger.json`.

### Not confirmed yet (needs the user's own credentials; resolved in Chunk 9)

| #   | Open point                                                                                                                                                                                                                                                                                  | Fallback if it turns out otherwise                                     |
| --- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------- |
| U1  | Thingiverse: the "App Token" shown on a user's own app (`thingiverse.com/apps/create`) works as `Authorization: Bearer`. The docs only describe the OAuth flow.                                                                                                                             | The settings text asks for an OAuth access token instead.              |
| U2  | Thingiverse: `direct_url` on `cdn.thingiverse.com` downloads without the token.                                                                                                                                                                                                             | Download `download_url` with the bearer header (Chunk 7, step 5).      |
| U3  | Thingiverse: live search hits carry every `thing_schema` field.                                                                                                                                                                                                                             | Every field except `id` and `name` is optional in the response struct. |
| U4  | MyMiniFactory: a `licenses[]` entry of type `store` marks a paid model.                                                                                                                                                                                                                     | `free` stays `true` for every result.                                  |
| U5  | Cults3D: `creationsSearchBatch` accepts `offset`.                                                                                                                                                                                                                                           | One page only: `has_more` is `false`.                                  |
| U6  | Printables: `fileType: stl` also fetches the 3MF/STEP/OBJ entries of `stls`. **Resolved (Wave 1 gate, 2026-12-03):** yes for `.3mf` — model 1779532, file 7412880 `helmet with visor.3mf` returned `ok: true` and a `files.printables.com/…/helmet-with-visor.3mf` link (200, no redirect). | Map the file extension to the enum value the API names in its error.   |
| U7  | Nexprint `licenseType` and Makeronline `license` are integer codes with no published mapping.                                                                                                                                                                                               | Those two sites show no licence; the page link carries it.             |

---

## User Stories

### US-1: Search several sites at once

**As a** user looking for a model
**I want to** type one query on the import page
**So that** I see results from every enabled site without opening each one

#### Acceptance Criteria

- [ ] The import page has one search box; pressing Enter or the Search button queries every enabled site in parallel.
- [ ] Each result shows thumbnail, title, author, site, licence (where the site gives one) and a link to its source page.
- [ ] Results from a fast site are shown while slower sites are still loading.
- [ ] A "Load more" button fetches the next page from every site that has more.

#### Technical Notes

The frontend fans out one backend call per site (Decision 1). Searching is on submit, never per
keystroke: each search is one request to every enabled third-party API.

### US-2: See which sites answered

**As a** user
**I want to** see per site whether it returned results, failed or needs a key
**So that** I know what the list covers

#### Acceptance Criteria

- [ ] Every site has a chip showing: loading, result count, failure (with the reason as tooltip), or "needs API key".
- [ ] A site that fails or exceeds the 10 s timeout leaves the other sites' results untouched.
- [ ] Clicking a chip turns the site off or on; the choice is saved in the configuration.

### US-3: Filter the results

**As a** user
**I want to** filter by site and to free models only
**So that** the list matches what I can use

#### Acceptance Criteria

- [ ] Turning a site's chip off hides its results without a new search.
- [ ] A "Free only" checkbox hides results whose `free` flag is `false`.

### US-4: One card per model across sites

**As a** user
**I want to** see a model that is listed on several sites once
**So that** the list is not padded with cross-posts

#### Acceptance Criteria

- [ ] Results from different sites with the same normalised title and the same normalised author are merged into one card.
- [ ] The merged card lists every source site, each linking to its own page.
- [ ] The card's import action uses the first source that supports direct import; without one it opens the first source's page.
- [ ] Two results from the same site are never merged.

#### Technical Notes

The match is deliberately strict (Decision 3): a missed duplicate costs one extra card, a wrong
merge hides a distinct model behind another one's thumbnail.

### US-5: Import a result

**As a** user
**I want to** import a result with one click
**So that** it lands in my library as a group with its source URL and tags

#### Acceptance Criteria

- [ ] On a direct-import site, "Import" downloads every importable file of the model (STL, 3MF, OBJ, STEP, G-code) and creates one group named after the model, as `prettify_file_name` renders the title (`_`, `-` and `+` become spaces).
- [ ] Every imported model has the result's page URL as its link, and the result's tags become labels the same way a deep-link import does it.
- [ ] The import works for a local account and for an online account (upload to the remote server).
- [ ] On an open-page site, the action opens the model page in the built-in browser (desktop) or a new tab (web).
- [ ] After the import, going back to the import page still shows the search results.
- [ ] A failed download shows the reason and imports nothing.

### US-6: Supply API keys

**As a** user
**I want to** enter my own Thingiverse, MyMiniFactory and Cults3D credentials in the settings
**So that** those sites are searched too

#### Acceptance Criteria

- [ ] The desktop settings page has a "Model sites" card with one masked field per credential and a link to where each is created.
- [ ] A site without its credential is shown as "needs API key" and is never queried.
- [ ] A rejected credential shows "<site> rejected the credentials" on that site's chip.
- [ ] No credential ever appears in a log line, an error message or a request URL shown to the user.

---

## Technical Analysis

### Data/Schema Changes

No database changes. `Configuration` (`service/src/configuration.rs`, mirrored in
`src/lib/api/shared/settings_api.ts`) gains five fields, all covered by the struct's existing
`#[serde(default)]`:

| Field                         | Type          | Default         | Purpose                                |
| ----------------------------- | ------------- | --------------- | -------------------------------------- |
| `thingiverse_token`           | `String`      | `""`            | Bearer token for `api.thingiverse.com` |
| `myminifactory_api_key`       | `String`      | `""`            | `key` query parameter                  |
| `cults3d_username`            | `String`      | `""`            | HTTP Basic user (the Cults nick)       |
| `cults3d_api_key`             | `String`      | `""`            | HTTP Basic password                    |
| `model_search_disabled_sites` | `Vec<String>` | `["Sketchfab"]` | Sites the user turned off              |

`model_search_disabled_sites` holds site names as strings, not `ModelSite` values: the settings
file is parsed as a whole, so one unknown enum value (a site removed in a later version, or a
downgrade) would make `read_configuration` panic at startup.

### New Files

| File                                                | Purpose                                                                       |
| --------------------------------------------------- | ----------------------------------------------------------------------------- |
| `service/src/model_search_service.rs`               | `ModelSite`, result types, `sites`, `search`, `download`, shared HTTP helpers |
| `service/src/model_search_service/printables.rs`    | Printables search and file list                                               |
| `service/src/model_search_service/makerworld.rs`    | MakerWorld search                                                             |
| `service/src/model_search_service/sketchfab.rs`     | Sketchfab search                                                              |
| `service/src/model_search_service/crealitycloud.rs` | Creality Cloud search                                                         |
| `service/src/model_search_service/nexprint.rs`      | Nexprint search                                                               |
| `service/src/model_search_service/makeronline.rs`   | Makeronline search                                                            |
| `service/src/model_search_service/voxelshare.rs`    | VoxelShare search                                                             |
| `service/src/model_search_service/thingiverse.rs`   | Thingiverse search and file list                                              |
| `service/src/model_search_service/myminifactory.rs` | MyMiniFactory search                                                          |
| `service/src/model_search_service/cults3d.rs`       | Cults3D search                                                                |
| `src-tauri/src/api/model_search_api.rs`             | Three Tauri commands                                                          |
| `src/lib/api/shared/model_search_api.ts`            | `IModelSearchApi`, result types, `mergeSearchResults`                         |
| `src/lib/api/shared/model_search_api.test.ts`       | Merge and dedupe tests                                                        |
| `src/lib/api/tauri/model_search.ts`                 | Desktop implementation                                                        |
| `src/lib/api/tauri/model_search.test.ts`            | Desktop implementation tests                                                  |
| `src/lib/model_search.svelte.ts`                    | Search state that survives the import page's status switch                    |
| `src/lib/model_search.svelte.test.ts`               | State tests                                                                   |
| `src/lib/components/view/model-site-search.svelte`  | Search box, site chips, result grid                                           |
| `src/lib/components/view/model-site-search.test.ts` | Component tests                                                               |
| `web/src/controller/model_search_controller.rs`     | Web routes                                                                    |
| `src/lib/api/web/model_search.ts`                   | Web implementation                                                            |
| `src/lib/api/web/model_search.test.ts`              | Web implementation tests                                                      |
| `docs/model-search.md`                              | Reference: site matrix, credentials, how to add a site                        |

### Modified Files

| File                                      | Changes                                                                      |
| ----------------------------------------- | ---------------------------------------------------------------------------- |
| `service/src/lib.rs`                      | `pub mod model_search_service;`                                              |
| `service/src/configuration.rs`            | Five fields, defaults, default test                                          |
| `service/src/download_file_service.rs`    | `download_file_with_client`; the existing functions share one default client |
| `src-tauri/src/api.rs`                    | `mod model_search_api;` + `pub use`                                          |
| `src-tauri/src/lib.rs`                    | Register three commands in `invoke_handler`                                  |
| `src/lib/api/shared/settings_api.ts`      | Five `Configuration` fields, `SettingSection.ModelSites`                     |
| `src/lib/api/tauri/settings.ts`           | `SettingSection.ModelSites` in `availableSections`                           |
| `src/lib/api/tauri/init.ts`               | Register `IModelSearchApi`                                                   |
| `src/lib/api/tauri-online/init.ts`        | Register `IModelSearchApi` with the online import api                        |
| `src/routes/import/+page.svelte`          | Render the search; hide the other cards while a search is active             |
| `src/routes/import/page.test.ts`          | Cover the new idle layout                                                    |
| `src/routes/settings/+page.svelte`        | "Model sites" card                                                           |
| `src/routes/settings/page.test.ts`        | Credential field test                                                        |
| `web/src/controller.rs`                   | `pub mod model_search_controller;`                                           |
| `web/src/app.rs`                          | Merge the new router                                                         |
| `src/lib/api/web/init.ts`                 | Register `IModelSearchApi`                                                   |
| `src/lib/api/web/internal_browser_api.ts` | `window.open` with `noopener,noreferrer`                                     |
| `web/README.md`                           | Document the config keys                                                     |
| `README.md`                               | Feature mention                                                              |

### Backend contract (types fixed in Chunk 1; sites are added by Chunks 1, 2, 4, 7)

```rust
// service/src/model_search_service.rs
// Final variant order. It is the site order (see "Site Support Matrix"); a chunk that adds a
// site inserts its variant at this position.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display, strum::EnumIter)]
pub enum ModelSite {
    Printables, MakerWorld, Thingiverse, MyMiniFactory, Cults3d,
    CrealityCloud, Nexprint, Makeronline, VoxelShare, Sketchfab,
}

#[derive(Serialize)]
pub struct SiteInfo {
    pub site: ModelSite,
    pub name: &'static str,                    // display name: "Printables", "Cults3D", "Creality Cloud", …
    pub home_url: &'static str,
    /// Where the user creates the credential; `None` when the site needs none.
    pub credential_url: Option<&'static str>,
    /// `false` when the site needs a credential that is not set.
    pub usable: bool,
    /// Whether the app can download a result itself; otherwise the result opens in the browser.
    pub direct_import: bool,
}

#[derive(Serialize)]
pub struct SearchResult {
    pub site: ModelSite,
    pub id: String,
    pub title: String,
    pub author: Option<String>,
    pub thumbnail_url: Option<String>,         // https only
    pub page_url: String,                      // https only
    pub license: Option<String>,
    pub free: bool,
    pub tags: Vec<String>,
    pub direct_import: bool,
}

#[derive(Serialize)]
pub struct SearchPage {
    pub results: Vec<SearchResult>,
    pub total: Option<u64>,                    // `None` when the site reports no total
    pub has_more: bool,
}

/// A file a site offers for a result.
pub struct RemoteFile { pub name: String, pub url: String }

/// What the app asks a site for per page. A site with a fixed page size returns its own.
pub const PAGE_SIZE: u32 = 20;

pub fn sites(configuration: &Configuration) -> Vec<SiteInfo>;
/// `page` is 1-based.
pub async fn search(site: ModelSite, text: &str, page: u32, configuration: &Configuration)
    -> Result<SearchPage, ServiceError>;
/// Downloads every importable file of result `id` into a fresh directory named after `title`.
pub async fn download(site: ModelSite, id: &str, title: &str, configuration: &Configuration)
    -> Result<DownloadResult, ServiceError>;
```

`ModelSite` serialises as its variant name (`"Printables"`, `"Cults3d"`, `"CrealityCloud"`). That
string is the site's id everywhere: in JSON, in `model_search_disabled_sites`, in the web route.
`SiteInfo.name` is only for display.

Every site module has the same shape (credential parameters only where the site needs them):

```rust
// service/src/model_search_service/<site>.rs
pub const API_BASE: &str = "https://…";
pub async fn search(api_base: &str, text: &str, page: u32 /*, credentials */) -> Result<SearchPage, ServiceError>;
// direct-import sites only (printables, thingiverse):
pub const DOWNLOAD_HOSTS: &[&str] = &["…"];
pub async fn files(api_base: &str, id: &str /*, credentials */) -> Result<Vec<RemoteFile>, ServiceError>;
```

`api_base` is a parameter so tests point it at a Wiremock server, the pattern
`service/src/makerworld_service.rs` already uses.

**Adding a site** (what Chunks 2, 4 and 7 each do): one module file; one `ModelSite` variant at its
place in the order; one arm in each `match` over `ModelSite` (the compiler lists them: `name`,
`home_url`, `credential_url`, `direct_import`, `usable`, `search`, and `download` when it has
`files`); Wiremock tests; one `#[ignore]` live test.

### Tauri commands

| Command                  | Arguments (JS)         | Returns                                  |
| ------------------------ | ---------------------- | ---------------------------------------- |
| `get_model_search_sites` | none                   | `SiteInfo[]`                             |
| `search_model_site`      | `{ site, text, page }` | `SearchPage`                             |
| `download_search_result` | `{ site, id, title }`  | `DownloadResult` (`path` is a directory) |

### API Endpoints (web build, Chunk 8)

All under `/api/v1`, behind `login_required!(Backend)`.

| Method | Path                               | Description                                                                             |
| ------ | ---------------------------------- | --------------------------------------------------------------------------------------- |
| GET    | `/model_search/sites`              | `SiteInfo[]` from the server's configuration                                            |
| GET    | `/model_search/{site}?text=&page=` | `SearchPage`                                                                            |
| POST   | `/model_search/{site}/import`      | Body `{ id, title, page_url, tags }`; downloads, imports, returns `ImportedModelsSet[]` |

### Frontend contract (fixed in Chunk 3)

```typescript
// src/lib/api/shared/model_search_api.ts
export interface ModelSiteInfo {
  site: string;
  name: string;
  home_url: string;
  credential_url: string | null;
  usable: boolean;
  direct_import: boolean;
}
export interface ModelSearchResult {
  site: string;
  id: string;
  title: string;
  author: string | null;
  thumbnail_url: string | null;
  page_url: string;
  license: string | null;
  free: boolean;
  tags: string[];
  direct_import: boolean;
}
export interface ModelSearchPage {
  results: ModelSearchResult[];
  total: number | null;
  has_more: boolean;
}
/** One card: `sources` holds every site's listing of the model in site order, `primary` is one of them. */
export interface MergedSearchResult {
  primary: ModelSearchResult;
  sources: ModelSearchResult[];
}

export const IModelSearchApi = Symbol("IModelSearchApi");
export interface IModelSearchApi {
  getSites(): Promise<ModelSiteInfo[]>;
  search(site: string, text: string, page: number): Promise<ModelSearchPage>;
  /** Downloads and imports `result`; only called for a `direct_import` result. */
  importResult(result: ModelSearchResult): Promise<void>;
}

export function mergeSearchResults(
  resultsBySite: Record<string, ModelSearchResult[]>,
  siteOrder: string[],
): MergedSearchResult[];
```

### How an import reuses the existing path

1. `download_search_result` downloads the files into a fresh temp directory
   (`export_service::get_temp_dir("download")`) plus a subdirectory named with
   `util::cleanse_evil_from_name(title)`.
2. The frontend passes that directory to the existing `TauriImportApi.importRemoteFiles([dir], true,
   result.page_url, result.tags)`.
3. `import_service::import_path` sees a directory, so `import_models_from_dir` creates one import set
   named `prettify_file_name(dir)`, every model gets `origin_url` as its link, and
   `add_labels_from_source_tags` turns the tags into labels. For an online account the overridden
   `TauriWebImportApi.startImportProcess` uploads the same directory and groups it client-side.

Nothing in `import_service.rs` or `tauri_import.ts` changes. `download_file_service.rs` gains one
function that takes the HTTP client (Chunk 1, step 7); its existing functions behave as before.

### Conventions Checklist

- [ ] Follows `AGENTS.md`, `docs/rust-style.md`, `docs/frontend-style.md`
- [ ] Reuses `download_file_service` (through its new client-taking entry point), `export_service::get_temp_dir`, `export_service::ensure_unique_file`, `util::cleanse_evil_from_name`, `util::run_bounded`, `import_service::is_supported_extension`, `TauriImportApi.importRemoteFiles`
- [ ] Errors are `ServiceError` / `ApplicationError` with `?`
- [ ] No new crate or npm dependency (`reqwest` json/query, `strum` derive, `percent-encoding`, `wiremock`, `futures` are already in `service/Cargo.toml`)

### Rules for every chunk

- First command of every session: `pwd && git branch --show-current`. It must print a path ending
  in `.claude/worktrees/multi-site-search` and `feat/multi-site-search`. Stop if not.
- `pnpm` is not on the PATH: run frontend commands as `mise exec -- pnpm <script>`.
- Rust: full-word identifiers; `{name}` inline in `format!`; a blank line before `return` and before
  a final expression that follows a block; every `use` at the top of the file, and inside
  `#[cfg(test)] mod tests` paths stay fully qualified (`super::search`, `wiremock::MockServer`);
  import a path only when the file uses it more than once; `foo.rs` + `foo/`, never `mod.rs`;
  `String::default()`, never `String::new()`; new branching goes in its own small named function
  (DeepSource fails long functions after clippy is green).
- Tests are written by a separate subagent, one per test surface, briefed in three steps (explain
  what is under test and why, list the cases, say where the tests go and which command runs them).
  Each test is seen failing once by breaking the line it guards, then the line is restored.
  Expected values come from the fixture or this plan, never from the code under test.
- The workspace lints with clippy `pedantic` + `nursery` and `unused_qualifications`. Do page
  arithmetic in `u64` (`u64::from(page) * u64::from(PAGE_SIZE) < total`,
  `u64::from(offset) + u64::try_from(items.len()).unwrap_or(u64::MAX) < total`): `page` comes from
  the caller and `u32` math can overflow. Once a name is imported, use the short name everywhere
  in that file.
- `util::run_bounded` needs `Send + 'static` futures: clone `api_base`, URLs and paths into an
  `async move` block. It returns results in completion order.
- Waves hold at most one Rust chunk: every Rust chunk compiles the `service` crate, so two of them
  in one checkout would break each other's builds mid-edit. A TypeScript chunk can run beside it.
- In a parallel wave (Waves 2 and 3) a chunk runs only its own language's commands. A Rust chunk:
  the cargo commands. A TypeScript chunk: `vitest` on its files, `pnpm run check`, `pnpm run lint`,
  and formatting of its own files only (`mise exec -- pnpm exec oxfmt <files>`). It runs no cargo
  command and does not start the app: `pnpm tauri dev` compiles `service` while the Rust chunk is
  mid-edit, and the dev server port 9435 is fixed, so two runs collide. Its end-to-end checks are
  marked "(wave gate)" and run there. `pnpm run check` and `lint` cover the whole project, so an
  error in a file outside your write set belongs to the parallel chunk: report it, do not fix it.
- After editing `.svelte` or `.svelte.ts` files run the Svelte MCP `svelte-autofixer` on them until clean.
- Full check (a chunk alone in its wave runs it before claiming done; a parallel wave runs it at
  its wave gate): `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets`,
  `cargo test -p service` (plus `-p web` / `-p mesh-organiser` when touched), `mise exec -- pnpm run check`,
  `mise exec -- pnpm run lint`, `mise exec -- pnpm run format:check`, `mise exec -- pnpm run test`.
- Live tests: `cargo test -p service model_search -- --ignored` runs all of them;
  `cargo test -p service -- --ignored live_printables` runs one site's (a name filter after `--`
  is OR-ed with the one before it, so do not combine the two).
- Desktop end-to-end runs use a scratch profile: `XDG_DATA_HOME` and `XDG_CONFIG_HOME` set to
  scratch directories, a `settings.json` with an explicit `data_path`, started inside
  `dbus-run-session` so it never reaches the installed app or its database.
- Commits: commitizen style, no AI attribution, no push. Stage by explicit path and name the same
  paths again after `--` on the commit command: in a parallel wave the index is shared, and a
  commit without paths would take the other chunk's staged files with it. Do not commit changes to
  `Cargo.lock`, `package.json`, `pnpm-lock.yaml` or `mise.toml`.

---

## Decisions & Trade-offs

### Decision 1: Where the per-site fan-out happens

**Options:**

1. One backend command that queries every site and returns a merged list - one round trip, but the slowest site (up to the timeout) delays every result, and per-site status needs its own response shape.
2. One backend call per site, issued in parallel by the frontend - results render as each site answers, a failure is just that call's rejection, and the backend stays a thin dispatcher.

**Chosen:** Option 2
**Rationale:** It is the literal reading of "a site that fails or times out doesn't block the others", and it removes the fan-out, timeout and status-aggregation code from the backend.

### Decision 2: How each site is queried

**Options:**

1. Official APIs only - Thingiverse, MyMiniFactory, Cults3D, Sketchfab; leaves out the sites most used for printing.
2. Official API where one exists, the site's own public JSON endpoint otherwise, never HTML scraping and never anything behind a bot challenge.

**Chosen:** Option 2
**Rationale:** Printables, MakerWorld, Creality Cloud, Nexprint, Makeronline and VoxelShare answer a plain client without credentials. Sites that answer with a challenge page or reject non-browser clients are left out rather than worked around. The app identifies itself with `User-Agent: mesh-organiser/<version>`, sends one request per site per search, and only when the user submits.

### Decision 3: What counts as the same model on two sites

**Options:**

1. Same normalised title - catches re-uploads by other people, but merges unrelated models with generic titles ("Benchy", "Phone stand").
2. Same normalised title **and** same normalised author, across different sites only.
3. Compare files or thumbnails - accurate, but needs the files before the user picked anything.

**Chosen:** Option 2
**Rationale:** A missed duplicate shows one extra card; a wrong merge hides a model. Known ceiling: an author with different handles per site ("Prusa Research" / "Prusa3D") is not merged. The merge function carries a `ponytail:` comment naming that ceiling and the upgrade path (fuzzy author match, or a file hash after download).

### Decision 4: Where credentials live

**Options:**

1. `Configuration` (`settings.json` on desktop, the server's config file on web) - plain text, zero new code paths.
2. OS keychain - needs a new dependency and a second storage path, and the web server still needs a file.
3. A Thingiverse/MyMiniFactory app shipped with the project - a shared secret in an open-source repo, and Thingiverse caps an unapproved app at 10 users.

**Chosen:** Option 1
**Rationale:** The settings file already holds the data path and the database holds sync tokens; each user's own key keeps every site's per-app limits per user. The settings card says the keys are stored unencrypted.

### Decision 5: Sites without a download API

**Options:**

1. Leave them out of the search.
2. Show their results and open the model page in the built-in browser, where the existing download capture (`on_download`, slicer deep links) imports the file.
3. Reuse the built-in browser's login cookies to download in the background.

**Chosen:** Option 2
**Rationale:** It reuses a flow that exists and works with the user's own login. Option 3 means reading another site's session cookies, which this plan does not do.

### Decision 6: Web build

**Options:**

1. Desktop only.
2. Also the web build: the server makes the requests with keys from its config file.

**Chosen:** Option 2, as its own chunk (Chunk 8) that can be dropped
**Rationale:** The search lives in the `service` crate both binaries share, so the web build costs one controller and one frontend class. The routes sit behind login, take only a site enum, a bounded text and a numeric id, and fetch only from each site's fixed host. Dropping Chunk 8 ships desktop-only with no other change.

### Decision 7: Search on submit

**Chosen:** Enter or the Search button, not the debounced `SearchInput` component.
**Rationale:** A keystroke search would send one request per enabled site every 200 ms to third-party APIs; Thingiverse's limit is 300 requests per 5 minutes.

### Decision 8: No stub modules

**Chosen:** Each provider chunk adds its own enum variants and `match` arms to `model_search_service.rs`.
**Rationale:** Pre-declaring ten sites with placeholder modules would only buy parallel Rust chunks, and those cannot share one checkout anyway (they compile the same crate). The Rust chunks are in different waves, so they can all edit the dispatch file.

---

## Risks and interactions with existing code

| #   | Risk / interaction                                                                                                                                                                        | Handling                                                                                                                                                                                                                                                                      |
| --- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| R1  | `importRemoteFiles` flips the import page to the progress view, which unmounts the search.                                                                                                | Search state lives in `src/lib/model_search.svelte.ts`, not in the component (Chunk 5).                                                                                                                                                                                       |
| R2  | `reqwest::Error` prints the request URL; MyMiniFactory's key is a query parameter.                                                                                                        | Every provider sends through one helper that calls `reqwest::Error::without_url` (Chunk 1).                                                                                                                                                                                   |
| R3  | The settings page hands the whole `Configuration`, now with keys, to the main window. The "Browse models" window loads third-party pages.                                                 | `src-tauri/capabilities/*.json` list only the `main` window. Chunk 1 verifies from the browse window's devtools that `invoke("get_configuration")` is rejected; if it is not, stop and report before any key field ships.                                                     |
| R4  | `new_window_with_url` does `url.parse().unwrap()`.                                                                                                                                        | Providers only emit `https` URLs that parse (`https_url` helper, Chunk 1); the UI opens only `https://` links.                                                                                                                                                                |
| R5  | Download URLs come from a site's API response, and the download helper follows redirects.                                                                                                 | `download` checks scheme `https` and the host against the site's `DOWNLOAD_HOSTS` before fetching; the download client follows a redirect only to a host on those lists and has connect and read timeouts (Chunk 1, step 4); `id` is parsed to `u64` before it reaches a URL. |
| R6  | Eight of the ten endpoints are the sites' own, undocumented, and can change.                                                                                                              | Each site fails alone; `#[ignore]` live tests per provider detect drift (`cargo test -p service model_search -- --ignored`).                                                                                                                                                  |
| R7  | Imports hold `import_mutex`; a result import queues behind a running import.                                                                                                              | Existing behaviour, unchanged.                                                                                                                                                                                                                                                |
| R8  | Branch `fix/http-plugin-tls` (#742) changes `Cargo.toml` / `Cargo.lock`.                                                                                                                  | This plan adds no dependency, so the two do not touch the same lines. `service` uses its own `reqwest` (feature `rustls`), not the plugin's.                                                                                                                                  |
| R9  | Thumbnails load straight from each site's CDN, so those hosts see the user's IP on a search.                                                                                              | Same exposure as browsing the site; `referrerpolicy="no-referrer"` on the images. Desktop release CSP already allows `img-src https:`.                                                                                                                                        |
| R10 | A model whose only files are zips imports nothing, because a directory import skips archives.                                                                                             | `download` fails with "No importable files" and the card offers the page instead. Marked with a `ponytail:` comment; unpacking is deferred.                                                                                                                                   |
| R11 | Terms of use: Thingiverse asks apps to respect licences and not redistribute; MyMiniFactory asks apps to link to the object page and keep licences.                                       | The card shows the licence and links to the source page; the source URL is stored on every imported model.                                                                                                                                                                    |
| R12 | `importRemoteFiles` passes `open_slicer_on_remote_model_import`: with that setting on, a direct import also opens the slicer.                                                             | Intended: it is the deep-link behaviour the issue asks to match. Stated in `docs/model-search.md`.                                                                                                                                                                            |
| R13 | VoxelShare mirrors models from other sites (its detail has a `sourceInfo.url`).                                                                                                           | A mirror merges with the original only when title and author match; otherwise it is a second card. Accepted.                                                                                                                                                                  |
| R14 | A web import downloads and imports inside one request; a large model can outlast a reverse proxy's timeout.                                                                               | Same as a large upload today. Documented in `web/README.md`.                                                                                                                                                                                                                  |
| R15 | `remove_stale_temp_dirs` reaps temp directories untouched for 5 minutes. A finished download that then waits longer than that on `import_mutex` behind another import can lose its files. | Existing behaviour for every deep-link download; the import then fails with a missing-path error rather than importing part of a model. Not changed here.                                                                                                                     |

---

## Dependencies

### Prerequisites

- [ ] None in the codebase. No migration.
- [ ] For Chunk 9 only: the user's own Thingiverse token, MyMiniFactory API key and Cults3D nick + API key.

### External Dependencies

- None. No new crate and no new npm package.

---

## Execution Plan

### Progress Tracker

#### Wave 1 (sequential) — Backend contract

- [x] Chunk 1: Service core, Printables provider, configuration fields, Tauri commands

#### Wave 2 (parallel) — First providers and frontend API

- [x] Chunk 2: MakerWorld and Sketchfab providers (depends on Chunk 1)
- [x] Chunk 3: Frontend API layer, merge and dedupe, configuration types (depends on Chunk 1)

#### Wave 3 (parallel) — Vendor-site providers and user interface

- [x] Chunk 4: Creality Cloud, Nexprint, Makeronline and VoxelShare providers (depends on Chunk 2)
- [x] Chunk 5: Search UI on the import page (depends on Chunk 3)
- [x] Chunk 6: Credential settings card (depends on Chunk 3)

#### Wave 4 (sequential) — Credentialed providers

- [x] Chunk 7: Thingiverse, MyMiniFactory and Cults3D providers (depends on Chunk 4)

#### Wave 5 (sequential) — Web build

- [x] Chunk 8: Web build support (depends on Chunks 3, 7) — optional, see Decision 6

#### Wave 6 (sequential) — Live verification

- [ ] Chunk 9: Verify every site live with real credentials, reference doc (depends on all)

### Wave Conflict Matrix

| Chunk | Write Set                                                                                                                                                                                                                                                                                                      | Dependencies | Wave |
| ----- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------ | ---- |
| 1     | `service/src/model_search_service.rs`, `service/src/model_search_service/printables.rs`, `service/src/lib.rs`, `service/src/configuration.rs`, `service/src/download_file_service.rs`, `src-tauri/src/api/model_search_api.rs`, `src-tauri/src/api.rs`, `src-tauri/src/lib.rs`                                 | None         | 1    |
| 2     | `service/src/model_search_service.rs`, `service/src/model_search_service/makerworld.rs`, `service/src/model_search_service/sketchfab.rs`                                                                                                                                                                       | Chunk 1      | 2    |
| 3     | `src/lib/api/shared/model_search_api.ts`, `src/lib/api/shared/model_search_api.test.ts`, `src/lib/api/tauri/model_search.ts`, `src/lib/api/tauri/model_search.test.ts`, `src/lib/api/tauri/init.ts`, `src/lib/api/tauri-online/init.ts`, `src/lib/api/shared/settings_api.ts`, `src/lib/api/tauri/settings.ts` | Chunk 1      | 2    |
| 4     | `service/src/model_search_service.rs`, `service/src/model_search_service/{crealitycloud,nexprint,makeronline,voxelshare}.rs`                                                                                                                                                                                   | Chunk 2      | 3    |
| 5     | `src/lib/model_search.svelte.ts`, `src/lib/model_search.svelte.test.ts`, `src/lib/components/view/model-site-search.svelte`, `src/lib/components/view/model-site-search.test.ts`, `src/routes/import/+page.svelte`, `src/routes/import/page.test.ts`                                                           | Chunk 3      | 3    |
| 6     | `src/routes/settings/+page.svelte`, `src/routes/settings/page.test.ts`                                                                                                                                                                                                                                         | Chunk 3      | 3    |
| 7     | `service/src/model_search_service.rs`, `service/src/model_search_service/{thingiverse,myminifactory,cults3d}.rs`                                                                                                                                                                                               | Chunk 4      | 4    |
| 8     | `web/src/controller/model_search_controller.rs`, `web/src/controller.rs`, `web/src/app.rs`, `src/lib/api/web/model_search.ts`, `src/lib/api/web/model_search.test.ts`, `src/lib/api/web/init.ts`, `src/lib/api/web/internal_browser_api.ts`, `web/README.md`                                                   | Chunks 3, 7  | 5    |
| 9     | `docs/model-search.md`, `README.md`, plus any file a live finding requires (alone in its wave, so no conflict)                                                                                                                                                                                                 | Chunks 1–8   | 6    |

No file appears in two chunks of the same wave. `service/src/model_search_service.rs` is written by
Chunks 1, 2, 4 and 7, which are in waves 1, 2, 3 and 4. Each wave holds at most one Rust chunk.
Chunks 4 and 7 depend on the chunk before them only because they edit the same dispatch file.

### Wave gates

Waves 2 and 3 run chunks side by side in one checkout. When every chunk of such a wave has
committed, and before the next wave starts, the orchestrating session runs, in this order:

1. `cargo fmt --all` and the full check from "Rules for every chunk".
2. The end-to-end checks marked "(wave gate)" in that wave's chunks, one app run at a time.

A failure goes back to the chunk that owns the file. The next wave starts only when the gate is clean.

---

### Chunk 1: Service core, Printables provider, configuration fields, Tauri commands

**Status:** Complete (0947bf69; Wave 1 gate passed 2026-12-03)
**Wave:** 1
**Estimated Context:** ~90k tokens
**Complexity:** High

#### Scope

Files to create/modify:

- `service/src/model_search_service.rs` - types, dispatch, shared helpers
- `service/src/model_search_service/printables.rs` - full provider
- `service/src/lib.rs` - module declaration
- `service/src/configuration.rs` - five fields
- `service/src/download_file_service.rs` - a variant of `download_file_to` that takes the HTTP client
- `src-tauri/src/api/model_search_api.rs`, `src-tauri/src/api.rs`, `src-tauri/src/lib.rs` - commands

#### Prerequisites

- None (Wave 1)

#### Detailed Steps

1. **Read first**
   - `service/src/makerworld_service.rs` (the `CLIENT` + `get_json` + `api_base` test pattern to copy),
     `service/src/download_file_service.rs` (`download_file_to`), `service/src/export_service.rs`
     (`get_temp_dir`), `service/src/util.rs` (`cleanse_evil_from_name`, `run_bounded`, `path_to_utf8`),
     `service/src/import_service.rs` (`is_supported_extension`), `docs/rust-style.md`.

2. **Configuration fields** (`service/src/configuration.rs`)
   - Add the five fields from "Data/Schema Changes" to the struct and to `Default`, with a doc
     comment on each credential naming the site and how it is sent.
   - `model_search_disabled_sites` defaults to `vec![String::from("Sketchfab")]`.
   - Extend `configuration_default_has_expected_values` with the five defaults.

3. **Types and site metadata** (`service/src/model_search_service.rs`)
   - `mod printables;` after the `use` block.
   - Add the types from "Backend contract" exactly as written there, except that `ModelSite` has the
     single variant `Printables` for now.
   - `impl ModelSite`: `const fn`s `name`, `home_url`, `credential_url`, `direct_import`, each a
     `match`. Printables: `"Printables"`, `"https://www.printables.com/"`, `None`, `true`.
   - `fn usable(site: ModelSite, _configuration: &Configuration) -> bool`: a `match` that is `true`
     for Printables. The parameter keeps its underscore until Chunk 7 reads it.
   - `pub fn sites(configuration)`: one `SiteInfo` per `ModelSite::iter()` value (needs
     `use strum::IntoEnumIterator as _;`), in enum order.

4. **Shared helpers** (same file)
   - `static CLIENT: LazyLock<Option<reqwest::Client>>` built with `.timeout(Duration::from_secs(10))`
     and `.user_agent(concat!("mesh-organiser/", env!("CARGO_PKG_VERSION")))`. Comment: the timeout is
     what keeps one hung site from holding its chip in "loading" forever.
   - `fn client() -> Result<&'static reqwest::Client, ServiceError>`: `InternalError("HTTP client unavailable")` when `None`.
   - `async fn send_json<T: DeserializeOwned>(site: ModelSite, request: reqwest::RequestBuilder) -> Result<T, ServiceError>`:
     1. `request.send()`.
     2. When the status is `401` or `403` **and** `site.credential_url().is_some()`: return
        `ServiceError::InternalError(format!("{} rejected the credentials", site.name()))`. On a
        keyless site a `403` is a block, not a credential problem, so it falls through to step 3.
     3. `.error_for_status()`, then `.json()`.

     Map the send, status and JSON errors with `.map_err(|e| ServiceError::DownloadError(e.without_url()))`.
     Comment: `without_url` because a key can sit in the query string and `reqwest::Error` prints
     the URL. Site modules reach this as `super::send_json`.

   - `fn https_url(value: &str) -> Option<String>`: `reqwest::Url::parse`, keep only scheme `https`.
     Used for every `page_url` and `thumbnail_url` that comes out of a response.
   - `fn numeric_id(id: &str) -> Result<u64, ServiceError>`: parse, `InternalError("Invalid model id")`
     on failure. Comment: so only digits ever reach an API path or body.
   - `const fn offset(page: u32) -> u32`: `page.saturating_sub(1).saturating_mul(PAGE_SIZE)`
     (`Ord::max` is not callable in a `const fn`).
   - `static DOWNLOAD_CLIENT: LazyLock<Option<reqwest::Client>>` for the file downloads: the same
     user agent, `.connect_timeout(Duration::from_secs(10))`, `.read_timeout(Duration::from_secs(30))`
     (a limit on silence between chunks, so a large file still finishes while a stalled one fails),
     and `.redirect(reqwest::redirect::Policy::custom(…))` that follows a redirect only while fewer
     than 5 were followed and `is_download_host(attempt.url())`, and otherwise `attempt.stop()`.
     `fn is_download_host(url: &reqwest::Url) -> bool`: scheme `https` and the host is in any
     site's `DOWNLOAD_HOSTS` (only Printables' for now; Chunk 7 adds Thingiverse's). A stopped
     redirect leaves a `3xx` response, which the download helper already reports as a failure.

5. **Dispatch** (same file)
   - `pub async fn search(site, text, page, configuration)`:
     - Reject an empty `text.trim()` with `InternalError("Empty search")`.
     - Reject `!usable(site, configuration)` with `InternalError(format!("{} needs an API key", site.name()))`.
     - `match site { ModelSite::Printables => printables::search(printables::API_BASE, text, page).await }`.
   - `pub async fn download(site, id, title, configuration)`:
     - `fn`-level `match site`: Printables →
       `(printables::files(printables::API_BASE, id).await?, printables::DOWNLOAD_HOSTS)`.
       A site without `files` (added by later chunks) returns
       `Err(InternalError(format!("{} models cannot be downloaded by the app", site.name())))`.
     - Pass both to `download_files(files, hosts, title)`.
   - `async fn download_files(files: Vec<RemoteFile>, allowed_hosts: &[&str], title: &str) -> Result<DownloadResult, ServiceError>`:
     1. Keep files where `import_service::is_supported_extension(Path::new(&file.name))`.
        `// ponytail: archives are skipped, so a zip-only model imports nothing; unpack them here when a site that mostly ships zips gets direct import.`
     2. Empty after filtering → `InternalError("No importable files")`.
     3. Every remaining URL must pass `is_allowed_download_url(url, allowed_hosts)` (parses, scheme
        `https`, `host_str()` equals one allowed host); otherwise `InternalError("Unexpected download host")`.
     4. Directory: `get_temp_dir("download").join(directory_name(title))`, created with `fs::create_dir`.
        `fn directory_name(title: &str) -> String`: the first 100 characters (`chars().take(100)`, so
        the cut is on a character boundary and the name stays under the 255-byte file-name limit) of
        `cleanse_evil_from_name(title)`, trimmed, and `"model"` when that is empty. The import turns
        the directory name into the group name with `prettify_file_name`.
     5. Download with `util::run_bounded(files, MAX_CONCURRENT_DOWNLOADS, …)` calling
        `download_file_service::download_file_with_client(client, &url, &directory)` (added in step 7
        of this chunk);
        `const MAX_CONCURRENT_DOWNLOADS: usize = 4` (the value `web_extensions_api.rs` uses for
        uploads). The helper names the saved file from the response (Content-Disposition, else the
        last URL segment), which need not be `RemoteFile.name`. When the saved path fails
        `is_supported_extension`, rename it to
        `export_service::ensure_unique_file(&directory, &cleanse_evil_from_name(&file.name))`;
        otherwise the directory import would skip it without an error.
     6. Any failed download: remove the directory (`fs::remove_dir_all`, error ignored) and return
        one of the errors. A partial model is never imported.
     7. Return `DownloadResult { path: path_to_utf8(&directory)?.to_string(), source_uri: None }`.
   - Split it in two so the download loop is testable: a Wiremock server is `http://127.0.0.1`, which
     the host check rejects by design. Steps 4-6 are `async fn download_into(client: &reqwest::Client, files: Vec<RemoteFile>, title: &str) -> Result<PathBuf, ServiceError>`;
     `download_files` does steps 1-3, calls it with `DOWNLOAD_CLIENT`, and returns the result of the
     last step. Tests drive `download_into` with a plain client and Wiremock URLs, and
     `download_files` only on the paths that make no request.
     `is_allowed_download_url` is tested on its own. No test-only flag reaches production code.

6. **Printables provider** (`service/src/model_search_service/printables.rs`)
   - `pub const API_BASE: &str = "https://api.printables.com";`, `pub const DOWNLOAD_HOSTS: &[&str] = &["files.printables.com"];`
   - Every call is `POST {api_base}/graphql/` with JSON `{ "query": …, "variables": … }` through `super::send_json`.
   - Search document (a `const &str`):
     ```graphql
     query ($query: String!, $limit: Int!, $offset: Int!) {
       result: searchPrints2(query: $query, limit: $limit, offset: $offset) {
         totalCount
         items {
           id
           name
           slug
           image {
             filePath
           }
           user {
             publicUsername
           }
           license {
             name
           }
           price
           premium
           tags {
             name
           }
         }
       }
     }
     ```
     If the API rejects `Int!` for `limit`/`offset`, use the type its error message names.
   - Mapping per item (a separate `fn to_result(item) -> Option<SearchResult>`):
     `id` = `id`; `title` = `name`; `author` = `user.publicUsername`;
     `thumbnail_url` = `https_url("https://media.printables.com/{image.filePath}")`;
     `page_url` = `https://www.printables.com/model/{id}-{slug}` (skip the item when `id` is not all digits);
     `license` = `license.name`; `tags` = `tags[].name`;
     `free` = `price` is null **and** `premium` is false; `direct_import` = `free`.
     `image`, `user`, `license`, `price` are nullable: `Option` with `#[serde(default)]`.
   - `SearchPage`: `total` = `Some(totalCount)`, `has_more` = `offset + items.len() < totalCount`
     (in `u64`, see "Rules for every chunk"; the same holds for every `has_more` formula in this plan).
   - A GraphQL error arrives as `200` with an `errors` array and no `data`: return
     `InternalError(first error message)`. Put the `{ data, errors }` wrapper and that check in the
     core file as `GraphQlResponse<T>` + `into_data`; Cults3D reuses it in Chunk 7.
   - `files(api_base, id)`:
     1. `numeric_id(id)?`.
     2. `query ($id: ID!) { print(id: $id) { stls { id name } } }`. `print: null` → `InternalError("Model not found")`.
     3. For each entry whose `name` has an importable extension (so no link is requested for a file
        that would be skipped), one mutation
        ```graphql
        mutation ($id: ID!, $printId: ID!) {
          getDownloadLink(
            id: $id
            printId: $printId
            fileType: stl
            source: model_detail
          ) {
            ok
            errors {
              field
              messages
            }
            output {
              link
            }
          }
        }
        ```
        run through `util::run_bounded` with the same bound of 4. `ok: false` → `InternalError` with
        the first `messages` entry. Result: `RemoteFile { name, url: link }`.
     4. Open point U6: confirm on a model whose `stls` holds a `.3mf` that `fileType: stl` returns its
        link. Record the answer in the plan; adjust the enum value only if the API says so.
        **Answer:** it does (see U6 in "Not confirmed yet"); the enum value stays `stl`.

7. **Download helper with a caller-supplied client** (`service/src/download_file_service.rs`)
   - **Test first** (this changes how every existing download is fetched): add Wiremock tests for
     today's `download_file_to` — the file is saved under its Content-Disposition name; without that
     header under the last URL segment; a `404` is an error — and run them green before the edit.
   - Give the private `download_file_to_dir` a `client: &reqwest::Client` parameter and replace
     `reqwest::get(url)` with `client.get(url).send()`.
   - Add `pub async fn download_file_with_client(client: &reqwest::Client, url: &str, dir: &Path) -> Result<DownloadResult, ServiceError>`.
   - `download_file_to` and `download_file` keep their signatures and pass a
     `static DEFAULT_CLIENT: LazyLock<reqwest::Client>` built with `reqwest::Client::new()`, which
     is what `reqwest::get` builds per call. Their behaviour does not change; the tests from the
     first bullet must still pass.

8. **Module declaration** (`service/src/lib.rs`): `pub mod model_search_service;` after `pub mod makerworld_service;`.

9. **Tauri commands** (`src-tauri/src/api/model_search_api.rs`)
   - `get_model_search_sites(state) -> Result<Vec<SiteInfo>, ApplicationError>`: `Ok(model_search_service::sites(&state.get_configuration()))`.
   - `search_model_site(site: ModelSite, text: &str, page: u32, state) -> Result<SearchPage, ApplicationError>`.
   - `download_search_result(site: ModelSite, id: &str, title: &str, state) -> Result<DownloadResult, ApplicationError>`.
   - `src-tauri/src/api.rs`: `mod model_search_api;` and `pub use model_search_api::*;` in alphabetical position.
   - `src-tauri/src/lib.rs`: add `api::get_model_search_sites`, `api::search_model_site`,
     `api::download_search_result` to `invoke_handler`. Nothing else in that file changes.

10. **Tests** (separate subagent; all in `#[cfg(test)] mod tests` of the file under test)

| Surface                                 | Case                                                                                       | Expected                                                                                                                                                                                                                                                                                                                                                                                                      |
| --------------------------------------- | ------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `printables::search`                    | Wiremock returns the search fixture                                                        | 2 results; first has id `3161`, title `3D BENCHY`, author `Prusa Research`, thumbnail `https://media.printables.com/media/prints/3161/images/20206_70fde6a0-6da1-4522-ba46-25f1bece7199/benchy.jpg`, page `https://www.printables.com/model/3161-3d-benchy`, licence `Creative Commons — Public Domain`, tags `boat, test, benchy, testmodel`, `free` and `direct_import` true; `total` 3906; `has_more` true |
| `printables::search`                    | item with `price` set                                                                      | `free` false, `direct_import` false                                                                                                                                                                                                                                                                                                                                                                           |
| `printables::search`                    | `page = 2`                                                                                 | request body `variables.offset` is 20 (Wiremock `body_partial_json`)                                                                                                                                                                                                                                                                                                                                          |
| `printables::search`                    | `200` with `{"errors":[{"message":"boom"}]}`                                               | `Err` containing `boom`                                                                                                                                                                                                                                                                                                                                                                                       |
| `printables::files`                     | id `3161`, one `.stl` and one `.pdf` in `stls`                                             | one `RemoteFile`, exactly one `getDownloadLink` call                                                                                                                                                                                                                                                                                                                                                          |
| `printables::files`                     | id `../1`                                                                                  | `Err`, zero requests (`expect(0)`)                                                                                                                                                                                                                                                                                                                                                                            |
| `printables::files`                     | `getDownloadLink` answers `ok: false`                                                      | `Err` with the API's message                                                                                                                                                                                                                                                                                                                                                                                  |
| `send_json`                             | `403` for Printables (a site without a credential) on a URL with `?key=secret`             | an HTTP status error that contains neither `rejected the credentials` nor `secret`                                                                                                                                                                                                                                                                                                                            |
| `send_json`                             | connection refused on a URL with `?key=secret`                                             | error text does not contain `secret`                                                                                                                                                                                                                                                                                                                                                                          |
| `offset`                                | pages 0, 1, 2, `u32::MAX`                                                                  | 0, 0, 20, no overflow panic                                                                                                                                                                                                                                                                                                                                                                                   |
| `https_url`                             | `https://a.b/c`, `http://a.b`, `javascript:alert(1)`, ``                                   | `Some`, `None`, `None`, `None`                                                                                                                                                                                                                                                                                                                                                                                |
| `is_allowed_download_url`               | allowed host, other host, `http` scheme, `files.printables.com.evil.test`                  | true, false, false, false                                                                                                                                                                                                                                                                                                                                                                                     |
| `directory_name`                        | `Benchy`, `a/b:c`, `..`, ``, a 300-character title, 150 `é`                                | `Benchy`, `a b c`, `unnamed`, `model`, its first 100 characters, 100 `é`                                                                                                                                                                                                                                                                                                                                      |
| `download_into`                         | two files served by Wiremock                                                               | directory named after the title holds both files                                                                                                                                                                                                                                                                                                                                                              |
| `download_into`                         | second file answers `500`                                                                  | `Err`, directory removed                                                                                                                                                                                                                                                                                                                                                                                      |
| `download_into`                         | `RemoteFile.name` is `part.stl`, served from `/files/12345` with no Content-Disposition    | the saved file is `part.stl`                                                                                                                                                                                                                                                                                                                                                                                  |
| `is_download_host`                      | `https://files.printables.com/x`, `http://files.printables.com/x`, `https://example.com/x` | true, false, false                                                                                                                                                                                                                                                                                                                                                                                            |
| `download_file_to` (existing behaviour) | the three cases of step 7                                                                  | pass before and after the edit                                                                                                                                                                                                                                                                                                                                                                                |
| `download_files`                        | only a `.zip` and a `.pdf`                                                                 | `Err("No importable files")`, zero requests                                                                                                                                                                                                                                                                                                                                                                   |
| `download_files`                        | a `.stl` on a host outside the allow list                                                  | `Err("Unexpected download host")`, zero requests                                                                                                                                                                                                                                                                                                                                                              |
| `search` dispatch                       | text of only spaces                                                                        | `Err("Empty search")`, zero requests                                                                                                                                                                                                                                                                                                                                                                          |
| `sites`                                 | default configuration                                                                      | one entry: Printables, `usable` true, `direct_import` true                                                                                                                                                                                                                                                                                                                                                    |

The search fixture is the first Printables response under "Evidence", trimmed to two items.
Add one `#[ignore]` live test `live_printables_search_and_files` that searches `benchy` against
the real API, asserts a non-empty page, and resolves the files of its first `direct_import` result.

#### Verification

- [x] `cargo test -p service model_search`, `cargo test -p service configuration` and `cargo test -p service download_file` pass.
- [x] End to end against the real site: `cargo test -p service -- --ignored live_printables` passes.
- [x] The full check from "Rules for every chunk" is clean.
- [x] The desktop app starts with a scratch profile (`mise exec -- pnpm tauri dev`); a file import and a slicer deep-link download (the path through the edited download helper) still work.
      Gate run: debug binary driven through WebKitWebDriver (`TAURI_WEBVIEW_AUTOMATION=true`). The file
      import went through the `tauri://drag-drop` handler (the native file dialog cannot be clicked);
      the `prusaslicer://open?file=<printables .3mf>` link reached the app as a second instance's argv,
      was downloaded, imported and handed to a stub custom slicer. `download_search_result` for
      Printables 3161 saved `3dbenchy.stl` at the API's `fileSize` (11285384 bytes) through
      `DOWNLOAD_CLIENT`; files.printables.com answers 200 without a redirect.
- [x] R3 check, once, by hand (it needs a display the tester can click): open "Browse models", open that window's devtools and run `window.__TAURI_INTERNALS__?.invoke("get_configuration")`. It must be undefined or reject. If it returns the configuration, stop and report.
      Gate run via WebDriver in the "Browse models" window on printables.com: rejects with
      `get_configuration not allowed. Plugin not found`; `get_model_search_sites`,
      `search_model_site` and `download_search_result` reject the same way.

> Verification MUST include at least one end-to-end check (not just unit tests).
> The app must be in a working state after this chunk completes.

#### Files Changed Summary

```
service/src/model_search_service.rs                 new: ModelSite, result types, sites/search/download, HTTP helpers
service/src/model_search_service/printables.rs      new: Printables search and file list
service/src/lib.rs                                  declare model_search_service
service/src/configuration.rs                        site credentials and disabled-site list
service/src/download_file_service.rs                download_file_with_client; shared default client
src-tauri/src/api/model_search_api.rs               new: three commands
src-tauri/src/api.rs                                declare and re-export model_search_api
src-tauri/src/lib.rs                                register the commands
```

#### Continuation Prompt

After completing this chunk, use `/clear` and paste:

> Continue implementing the Multi-Site Model Search plan from `docs/plans/multi-site-model-search.md`.
> Before starting:
>
> 1. Run `pwd && git branch --show-current`; it must show `.claude/worktrees/multi-site-search` and `feat/multi-site-search`
> 2. Run `git log --oneline -5` to see recent changes
> 3. Verify `cargo test -p service model_search` passes
>    Then:
> 4. Mark Chunk 1 as complete in the progress tracker
> 5. Read the plan file and proceed with Wave 2: Chunks 2 and 3 in parallel
> 6. Follow the detailed steps exactly as specified

---

### Chunk 2: MakerWorld and Sketchfab providers

**Status:** Complete (0f547fb9; Wave 2 gate passed 2026-12-03)
**Wave:** 2
**Estimated Context:** ~50k tokens
**Complexity:** Medium

#### Scope

Files to create/modify:

- `service/src/model_search_service/makerworld.rs` - new
- `service/src/model_search_service/sketchfab.rs` - new
- `service/src/model_search_service.rs` - two variants, their `match` arms, two `mod` lines

#### Prerequisites

- Chunk 1

#### Detailed Steps

1. **Register the sites** (`model_search_service.rs`): follow "Adding a site" under "Backend
   contract". `MakerWorld` goes after `Printables`, `Sketchfab` last. Metadata:

   | Site       | `name`     | `home_url`                | `credential_url` | `direct_import` |
   | ---------- | ---------- | ------------------------- | ---------------- | --------------- |
   | MakerWorld | MakerWorld | `https://makerworld.com/` | none             | false           |
   | Sketchfab  | Sketchfab  | `https://sketchfab.com/`  | none             | false           |

   Both are `usable`. `download` returns its "cannot be downloaded by the app" error for both.
   `search` arms: `makerworld::search(crate::makerworld_service::API_BASE, text, page)` and
   `sketchfab::search(sketchfab::API_BASE, text, page)`.

2. **MakerWorld** (`makerworld.rs`)
   - No `API_BASE` of its own: it uses `crate::makerworld_service::API_BASE`.
   - `GET {api_base}/api/v1/search-service/select/design2` with `.query(…)` for `keyword`, `limit`
     (`super::PAGE_SIZE`) and `offset` (`super::offset(page)`), through `super::send_json`.
   - Response: `{ total: u64, hits: [...] }`. Per hit: `id` (number), `title`, `slug`, `cover`,
     `license` (string, may be empty), `designCreator.name`, `tags` (strings), `is_point_redeemable` (bool).
     Everything except `id` and `title` is `#[serde(default)]`.
   - Mapping: `id` = the number as a string; `author` = `designCreator.name`;
     `thumbnail_url` = `https_url(cover)`; `page_url` = `https://makerworld.com/en/models/{id}-{slug}`
     (this form matches `makerworld_service::DESIGN_ID`, so the import's existing tag lookup works on it);
     `license` = `None` when empty; `free` = `!is_point_redeemable`; `direct_import` = false.
   - `total` = `Some(total)`; `has_more` = `offset + hits.len() < total`.

3. **Sketchfab** (`sketchfab.rs`)
   - `pub const API_BASE: &str = "https://api.sketchfab.com";`
   - `GET {api_base}/v3/search` with `type=models`, `downloadable=true`, `q`, `count=20`, and
     `cursor=<offset>` only when the offset is above 0.
   - Response: `{ next: Option<String>, results: [...] }`. Per result: `uid`, `name`,
     `user.displayName`, `viewerUrl`, `license.label` (the whole `license` can be null),
     `tags[].name`, `thumbnails.images[]` with `url` and `width`.
   - Thumbnail: the image with the smallest `width` that is at least 256; when none is that wide,
     the widest one. Its own function.
   - Mapping: `id` = `uid`; `page_url` = `https_url(viewerUrl)` (skip the result when it is not https);
     `free` = true (the request only asks for downloadable models); `direct_import` = false.
   - `total` = `None`; `has_more` = `next.is_some()`.

4. **Tests** (separate subagent)

   | Surface              | Case                                            | Expected                                                                                                                                                                                                                                                        |
   | -------------------- | ----------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
   | `makerworld::search` | fixture with 2 hits, `total` 4224, page 2       | request query has `keyword`, `limit=20`, `offset=20`; first result id `1245872`, page `https://makerworld.com/en/models/1245872-mini-articulated-dragon-02`, author `Printzee`, licence `Standard Digital File License`, `direct_import` false; `has_more` true |
   | `makerworld::search` | hit with `is_point_redeemable: true`            | `free` false                                                                                                                                                                                                                                                    |
   | `makerworld::search` | hit without `designCreator`, `cover`, `license` | result present, those fields `None`                                                                                                                                                                                                                             |
   | `makerworld::search` | `500`                                           | `Err`; text has no URL                                                                                                                                                                                                                                          |
   | `sketchfab::search`  | fixture with `next` set                         | `has_more` true, `total` `None`, id is the `uid`, licence `CC Attribution`                                                                                                                                                                                      |
   | `sketchfab::search`  | page 1 / page 2                                 | no `cursor` parameter / `cursor=20`                                                                                                                                                                                                                             |
   | `sketchfab::search`  | images of width 64, 256, 1024                   | the 256 one is the thumbnail                                                                                                                                                                                                                                    |
   | `sketchfab::search`  | `license: null`, `next: null`                   | licence `None`, `has_more` false                                                                                                                                                                                                                                |
   | `sites`              | default configuration                           | Printables, MakerWorld, Sketchfab in that order                                                                                                                                                                                                                 |
   | `download`           | site `MakerWorld`                               | `Err` containing `cannot be downloaded by the app`, zero requests                                                                                                                                                                                               |

   Fixtures are trimmed copies of the two responses under "Evidence". Add `#[ignore]` live tests
   `live_makerworld_search` and `live_sketchfab_search` (search `benchy`, assert a non-empty page
   whose first result has an `https` `page_url`).

#### Verification

- [x] `cargo test -p service model_search` passes.
- [x] End to end against the real sites: `cargo test -p service -- --ignored live_makerworld` and `cargo test -p service -- --ignored live_sketchfab` pass.
- [x] `cargo clippy --workspace --all-targets` and `cargo fmt --all -- --check` are clean.

> Verification MUST include at least one end-to-end check (not just unit tests).
> The app must be in a working state after this chunk completes.

#### Files Changed Summary

```
service/src/model_search_service/makerworld.rs   new: MakerWorld search
service/src/model_search_service/sketchfab.rs    new: Sketchfab search
service/src/model_search_service.rs              register MakerWorld and Sketchfab
```

#### Continuation Prompt

After completing this chunk, use `/clear` and paste:

> Continue implementing the Multi-Site Model Search plan from `docs/plans/multi-site-model-search.md`.
> Before starting:
>
> 1. Run `pwd && git branch --show-current`; it must show `.claude/worktrees/multi-site-search` and `feat/multi-site-search`
> 2. Run `git log --oneline -5` to see recent changes
> 3. Verify `cargo test -p service model_search` passes
>    Then:
> 4. Mark Chunk 2 as complete in the progress tracker
> 5. If Chunk 3 is also complete, proceed with Wave 3 (Chunks 4, 5, 6 in parallel); otherwise finish Chunk 3
> 6. Follow the detailed steps exactly as specified

---

### Chunk 3: Frontend API layer, merge and dedupe, configuration types

**Status:** Complete (647aac45, 9ac71b58; Wave 2 gate passed 2026-12-03)
**Wave:** 2
**Estimated Context:** ~60k tokens
**Complexity:** Medium

#### Scope

Files to create/modify:

- `src/lib/api/shared/model_search_api.ts` (+ `.test.ts`) - contract and `mergeSearchResults`
- `src/lib/api/tauri/model_search.ts` (+ `.test.ts`) - desktop implementation
- `src/lib/api/tauri/init.ts`, `src/lib/api/tauri-online/init.ts` - registration
- `src/lib/api/shared/settings_api.ts`, `src/lib/api/tauri/settings.ts` - configuration fields and settings section

#### Prerequisites

- Chunk 1 (command names and JSON shapes)

#### Detailed Steps

1. **Read first**: `src/lib/api/shared/tauri_import_api.ts`, `src/lib/api/tauri/tauri_import.ts`
   (`importRemoteFiles`, `downloadFile`), `src/lib/api/tauri/init.ts`, `src/lib/api/tauri-online/init.ts`,
   `src/lib/api/shared/settings_api.ts`, `docs/frontend-style.md`.

2. **Contract** (`src/lib/api/shared/model_search_api.ts`): the interfaces and symbol from
   "Frontend contract", exactly as written there.

3. **`mergeSearchResults(resultsBySite, siteOrder)`** (same file, pure function)
   - Input: each site's results in the order the site returned them (all loaded pages), and the
     site order from `getSites()`.
   - Order: round-robin by rank. Sort all results by (index within its site, index of its site in
     `siteOrder`; a site missing from `siteOrder` sorts after the known ones). The order then does
     not depend on which site answered first.
   - Key: `normaliseTitle(title) + "|" + normaliseAuthor(author)`.
     `normaliseTitle`: `normalize("NFKD")`, remove combining marks (`/\p{M}/gu`, so "résumé" becomes
     "resume" and not "re sume"), lower case, every run of characters that is not a letter or digit
     (`/[^\p{L}\p{N}]+/gu`) becomes one space, trim.
     `normaliseAuthor`: the same, but those runs are removed instead of replaced.
   - A result with a null or empty author, or whose normalised title is empty, is never merged.
   - Walk the ordered list. A result joins the existing card with its key unless that card already
     has a source from the same site; then it starts a new card.
   - `sources` are kept in `siteOrder`. `primary` is the first source with `direct_import`, else the
     first source. The card keeps the position of its first result.
   - Above the key function:
     `// ponytail: title + author must match exactly after normalising, so an author with a different handle per site is not merged; loosen the author match or compare file hashes after download if cross-posts slip through.`

4. **Desktop implementation** (`src/lib/api/tauri/model_search.ts`)

   ```typescript
   export class TauriModelSearchApi implements IModelSearchApi {
     protected importApi: TauriImportApi;
     constructor(importApi: TauriImportApi) {
       this.importApi = importApi;
     }
     // getSites  -> invoke("get_model_search_sites")
     // search    -> invoke("search_model_site", { site, text, page })
     // importResult:
     //   const download = await invoke<DownloadResult>("download_search_result",
     //     { site: result.site, id: result.id, title: result.title });
     //   Not awaited, like a deep-link import: the import page shows the progress.
     //   void this.importApi.importRemoteFiles([download.path], true, result.page_url, result.tags);
   }
   ```

   `importRemoteFiles` is called on the `TauriImportApi` instance, so an online account's
   `TauriWebImportApi` override uploads to the remote server without any extra code here.

5. **Registration**
   - `src/lib/api/tauri/init.ts`: next to `container.addSingleton(ITauriImportApi, tauriImport);`
     add `container.addSingleton(IModelSearchApi, new TauriModelSearchApi(tauriImport));`.
   - `src/lib/api/tauri-online/init.ts`: next to `container.addSingleton(ITauriImportApi, tauriImportApi);`
     add the same line with `tauriImportApi`.
   - Demo and share modes register nothing; the UI resolves the api with `optional`.

6. **Configuration types** (`src/lib/api/shared/settings_api.ts`)
   - Add the five fields to `Configuration` and to `configurationDefault()` with the Rust defaults
     (`model_search_disabled_sites: ["Sketchfab"]`).
   - Add `ModelSites` to `SettingSection`.
   - `src/lib/api/tauri/settings.ts`: add `SettingSection.ModelSites` to `availableSections()` after
     `SettingSection.ImportExport`. The web settings api does not list it (keys are server-side there).

7. **Tests** (separate subagent)

   | Surface                | Case                                                                | Expected                                                                                                                    |
   | ---------------------- | ------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------- |
   | `mergeSearchResults`   | Printables + MakerWorld, same title and author                      | one card, two sources, `primary` is the Printables one                                                                      |
   |                        | same title, different authors                                       | two cards                                                                                                                   |
   |                        | `3D Benchy!` by `Prusa Research` vs `3d benchy` by `prusa-research` | one card                                                                                                                    |
   |                        | `Résumé stand` vs `Resume stand`, same author                       | one card                                                                                                                    |
   |                        | author `null` on one side                                           | two cards                                                                                                                   |
   |                        | same site, same title and author twice                              | two cards                                                                                                                   |
   |                        | no source with `direct_import`                                      | `primary` is the first source in site order                                                                                 |
   |                        | sites A `[a1, a2]`, B `[b1, b2]`, order `[A, B]`                    | cards in order `a1, b1, a2, b2`                                                                                             |
   |                        | same input with the object keys inserted in the other order         | identical output                                                                                                            |
   |                        | a site missing from `siteOrder`                                     | its results still appear, after the known sites                                                                             |
   | `TauriModelSearchApi`  | `search("Printables", "benchy", 2)`                                 | `invoke` called with `search_model_site` and `{ site: "Printables", text: "benchy", page: 2 }`                              |
   |                        | `importResult(result)`                                              | `download_search_result` invoked with site, id, title; `importRemoteFiles` called with `[path]`, `true`, `page_url`, `tags` |
   |                        | `download_search_result` rejects                                    | `importResult` rejects; `importRemoteFiles` not called                                                                      |
   | `configurationDefault` | new fields                                                          | the five defaults                                                                                                           |

   Mock `@tauri-apps/api/core` the way `src/lib/api/tauri/tauri_import.test.ts` does.

#### Verification

- [x] `mise exec -- pnpm exec vitest run src/lib/api/shared/model_search_api.test.ts src/lib/api/tauri/model_search.test.ts` passes.
- [x] `mise exec -- pnpm run check` and `lint` show no error in this chunk's files.
- [x] End to end (wave gate; configuration round trip through the new types): start the desktop app with a scratch profile whose `settings.json` holds `"thingiverse_token": "abc"`, change any setting on the settings page, quit, and confirm `settings.json` still holds `"thingiverse_token": "abc"` and now `"model_search_disabled_sites": ["Sketchfab"]`.

> Verification MUST include at least one end-to-end check (not just unit tests).
> The app must be in a working state after this chunk completes.

#### Files Changed Summary

```
src/lib/api/shared/model_search_api.ts        new: IModelSearchApi, result types, mergeSearchResults
src/lib/api/shared/model_search_api.test.ts   new
src/lib/api/tauri/model_search.ts             new: desktop implementation
src/lib/api/tauri/model_search.test.ts        new
src/lib/api/tauri/init.ts                     register IModelSearchApi
src/lib/api/tauri-online/init.ts              register IModelSearchApi
src/lib/api/shared/settings_api.ts            site credentials, disabled-site list, ModelSites section
src/lib/api/tauri/settings.ts                 list the ModelSites section
```

#### Continuation Prompt

After completing this chunk, use `/clear` and paste:

> Continue implementing the Multi-Site Model Search plan from `docs/plans/multi-site-model-search.md`.
> Before starting:
>
> 1. Run `pwd && git branch --show-current`; it must show `.claude/worktrees/multi-site-search` and `feat/multi-site-search`
> 2. Run `git log --oneline -5` to see recent changes
> 3. Verify `mise exec -- pnpm run check` and `mise exec -- pnpm run test` pass
>    Then:
> 4. Mark Chunk 3 as complete in the progress tracker
> 5. If Chunk 2 is also complete, proceed with Wave 3 (Chunks 4, 5, 6 in parallel); otherwise finish Chunk 2
> 6. Follow the detailed steps exactly as specified

---

### Chunk 4: Creality Cloud, Nexprint, Makeronline and VoxelShare providers

**Status:** Complete (4aec6794; Wave 3 gate passed 2026-12-03)
**Wave:** 3
**Estimated Context:** ~80k tokens
**Complexity:** Medium

#### Scope

Files to create/modify:

- `service/src/model_search_service/{crealitycloud,nexprint,makeronline,voxelshare}.rs` - new
- `service/src/model_search_service.rs` - four variants, their `match` arms, the envelope helper

#### Prerequisites

- Chunk 2 (it edits the same dispatch file)

All four are printer vendors' model sites with the same response wrapper and no download without a
login, so all four are search-only.

#### Detailed Steps

1. **Register the sites** (`model_search_service.rs`), after `Cults3d`'s future place and before
   `Sketchfab`, in the order `CrealityCloud, Nexprint, Makeronline, VoxelShare`:

   | Site          | `name`         | `home_url`                       | `credential_url` | `direct_import` |
   | ------------- | -------------- | -------------------------------- | ---------------- | --------------- |
   | CrealityCloud | Creality Cloud | `https://www.crealitycloud.com/` | none             | false           |
   | Nexprint      | Nexprint       | `https://www.nexprint.com/`      | none             | false           |
   | Makeronline   | Makeronline    | `https://www.makeronline.com/`   | none             | false           |
   | VoxelShare    | VoxelShare     | `https://www.voxelshare.com/`    | none             | false           |

2. **Envelope helper** (`model_search_service.rs`)
   - All four wrap their payload: `{ "code": 0, "msg" | "message": …, "data" | "result": … }`, where
     `code` 0 is success.
   - `#[derive(Deserialize)] struct Envelope<T> { #[serde(default)] code: i64, #[serde(default, alias = "message")] msg: Option<String>, #[serde(default, alias = "result")] data: Option<T> }`
   - `fn into_data(self, site: ModelSite) -> Result<T, ServiceError>`: `data` when `code == 0` and it
     is present; otherwise `InternalError(format!("{}: {}", site.name(), msg or "unexpected response"))`.

3. **Creality Cloud** (`crealitycloud.rs`)
   - `pub const API_BASE: &str = "https://admin.crealitycloud.com";`
   - `POST {api_base}/api/cxy/smart_search/v1/model`, JSON `{ "page": page, "pageSize": 20, "keyword": text }`.
   - Payload (`result`): `{ list: [...], count }`. Per item: `id`, `groupName`, `urlAlias`,
     `license` (string), `totalPrice` (number), `isPay` (bool), `userInfo.nickName`, `covers[].url`.
   - Mapping: `title` = `groupName`; `author` = `userInfo.nickName`; `thumbnail_url` = `https_url(covers[0].url)`;
     `page_url` = `https_url("https://www.crealitycloud.com/model-detail/{urlAlias}")`, using `id`
     when the alias is empty (both forms resolve); `license` = `None` when empty;
     `free` = `totalPrice == 0 && !isPay`.
   - `total` = `Some(count)` (the site caps it at 1000); `has_more` = `page * 20 < count`.

4. **Nexprint** (`nexprint.rs`)
   - `pub const API_BASE: &str = "https://www.nexprint.com";`
   - `GET {api_base}/gateway/api/v1/model-library-server/model-base-info/search` with query
     `keyword`, `pageNo`, `pageSize=20`. The parameter is `pageNo`; `pageNum` is silently ignored.
   - Payload (`data`): `{ pageResult: { list: [...], total } }`. Per item: `modelId` (like `G5169713`),
     `modelName`, `authorName`, `coverImgUrl`.
   - Mapping: `id` = `modelId`, and skip the item unless it is ASCII alphanumeric;
     `page_url` = `https://www.nexprint.com/en/models/{modelId}`; `license` = `None` (U7);
     `free` = true (the list has no price field).
   - `total` = `Some(total)`; `has_more` = `page * 20 < total`.

5. **Makeronline** (`makeronline.rs`)
   - `pub const API_BASE: &str = "https://www.makeronline.com";`
   - `POST {api_base}/api/search/model/v2.8`, JSON `{ "keyword": text, "page": page, "print_type": 0 }`.
     `print_type` is required; the site fixes the page size at 50 and ignores a limit.
   - Payload (`data`): `{ page: { total, current_page, last_page }, data: [...] }`. Per item:
     `mold_id` (number), `title`, `user_display_name`, `mold_image`, `target_url`, `is_premium`.
   - Mapping: `id` = `mold_id` as a string; `page_url` = `https_url(target_url)` (skip otherwise);
     `license` = `None` (U7); `free` = `!is_premium`.
   - `total` = `Some(page.total)`; `has_more` = `current_page < last_page`.

6. **VoxelShare** (`voxelshare.rs`)
   - `pub const API_BASE: &str = "https://api.voxelshare.com";`
   - `POST {api_base}/api/v3/model/search/models`, JSON `{ "keyword": text, "pageNumber": page, "pageSize": 20 }`.
   - Payload (`data`): `{ items: [...] }`, no total. Per item: `modelId`, `modelName`,
     `creator.nickname`, `mainImage.url`, `modelUrl`, `license` (string), `free` (bool).
   - Mapping: `page_url` = `https_url(modelUrl)` (skip otherwise); `license` = `None` when empty.
   - `total` = `None`; `has_more` = `items.len() == 20`.

7. **Tests** (separate subagent)

   | Surface                 | Case                                                                            | Expected                                                                                                                                                                                                                                                                                              |
   | ----------------------- | ------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
   | `Envelope::into_data`   | `code` 0 with `data`; with `result`; `code` 4 + `msg`; `code` 0 without payload | payload; payload; `Err` with site name and the message; `Err`                                                                                                                                                                                                                                         |
   | `crealitycloud::search` | the "Evidence" fixture, page 2                                                  | body has `page` 2, `pageSize` 20, `keyword`; id `68189091bf737a7e52edcfbf`, title `Benchy Glass Shower Towel Hook`, author `Valeria Momo Mattia`, licence `CC BY-NC-ND`, page `https://www.crealitycloud.com/model-detail/benchy-glass-shower-towel-hook`, `free` true; `total` 1000; `has_more` true |
   | `crealitycloud::search` | `isPay: true`; empty `urlAlias`                                                 | `free` false; page URL ends in the id                                                                                                                                                                                                                                                                 |
   | `nexprint::search`      | the fixture, page 2                                                             | query has `pageNo=2`; id `G5169713`, title `Original 3D Benchy`, author `MaxStudios`, page `https://www.nexprint.com/en/models/G5169713`, licence `None`; `total` 230                                                                                                                                 |
   | `nexprint::search`      | `modelId` of `../x`                                                             | item skipped                                                                                                                                                                                                                                                                                          |
   | `makeronline::search`   | the fixture                                                                     | body has `print_type` 0; id `185790`, page `https://www.makeronline.com/model/Benchy-Mimic/185790.html`; `has_more` true for page 2 of 8, false for 8 of 8                                                                                                                                            |
   | `makeronline::search`   | `{"code":11111,"message":"The print type must be an integer."}`                 | `Err` containing that message                                                                                                                                                                                                                                                                         |
   | `voxelshare::search`    | fixture with 20 items / with 3 items                                            | `has_more` true / false; `total` `None`; licence `CC BY`; `free` from the field                                                                                                                                                                                                                       |
   | `sites`                 | default configuration                                                           | Printables, MakerWorld, CrealityCloud, Nexprint, Makeronline, VoxelShare, Sketchfab                                                                                                                                                                                                                   |

   Fixtures are trimmed copies of the responses under "Evidence". Add one `#[ignore]` live test per
   site (search `benchy`, assert a non-empty page whose first result has an `https` `page_url`).

#### Verification

- [x] `cargo test -p service model_search` passes.
- [x] End to end against the real sites: `cargo test -p service model_search -- --ignored` passes (every live test so far; all of them are keyless).
- [x] `cargo clippy --workspace --all-targets` and `cargo fmt --all -- --check` are clean.

> Verification MUST include at least one end-to-end check (not just unit tests).
> The app must be in a working state after this chunk completes.

#### Files Changed Summary

```
service/src/model_search_service/crealitycloud.rs   new: Creality Cloud search
service/src/model_search_service/nexprint.rs        new: Nexprint search
service/src/model_search_service/makeronline.rs     new: Makeronline search
service/src/model_search_service/voxelshare.rs      new: VoxelShare search
service/src/model_search_service.rs                 register the four sites, response envelope helper
```

#### Continuation Prompt

After completing this chunk, use `/clear` and paste:

> Continue implementing the Multi-Site Model Search plan from `docs/plans/multi-site-model-search.md`.
> Before starting:
>
> 1. Run `pwd && git branch --show-current`; it must show `.claude/worktrees/multi-site-search` and `feat/multi-site-search`
> 2. Run `git log --oneline -5` to see recent changes
> 3. Verify `cargo test -p service model_search` passes
>    Then:
> 4. Mark Chunk 4 as complete in the progress tracker
> 5. If Chunks 5 and 6 are also complete, proceed with Chunk 7; otherwise finish the remaining Wave 3 chunk
> 6. Follow the detailed steps exactly as specified

---

### Chunk 5: Search UI on the import page

**Status:** Complete (f92cefb9, 3ccafa66; Wave 3 gate passed 2026-12-03)
**Wave:** 3
**Estimated Context:** ~90k tokens
**Complexity:** High

#### Scope

Files to create/modify:

- `src/lib/model_search.svelte.ts` (+ `.test.ts`) - search state and actions
- `src/lib/components/view/model-site-search.svelte` (+ `.test.ts`) - the UI
- `src/routes/import/+page.svelte`, `src/routes/import/page.test.ts` - integration

#### Prerequisites

- Chunk 3

#### Detailed Steps

1. **Read first**: `src/routes/import/+page.svelte` and `page.test.ts`, `src/lib/import.svelte.ts`
   (the module-state pattern to copy), `src/lib/components/view/link-button.svelte` (the https-only
   link guard), `src/lib/components/view/search-input.test.ts` (component test pattern),
   `src/lib/components/ui/{card,badge,input,button,checkbox}`, `docs/frontend-style.md`. Use the
   Svelte MCP `list-sections` / `get-documentation` for runes questions.
   **Test first:** before editing `+page.svelte`, run `mise exec -- pnpm exec vitest run src/routes/import/page.test.ts`
   and note the result; it must still pass unchanged at the end, apart from added cases.

2. **State module** (`src/lib/model_search.svelte.ts`)
   - Why a module: `importRemoteFiles` switches the import page to its progress view and unmounts
     the search; module state brings the results back afterwards.
   - `interface SiteStatus { state: "idle" | "loading" | "done" | "failed"; page: number; hasMore: boolean; total: number | null; error: string | null; }`
   - `export const modelSearch = $state({ sites: [] as ModelSiteInfo[], text: "", submittedText: "", freeOnly: false, resultsBySite: {} as Record<string, ModelSearchResult[]>, statusBySite: {} as Record<string, SiteStatus> });`
   - Sites are keyed by `ModelSiteInfo.site` everywhere (state, configuration); `name` is only shown.
   - `enabledSites()`: sites with `usable` and whose `site` is not in `configuration.model_search_disabled_sites`.
   - `loadSites(api)`: fills `modelSearch.sites`; called on mount, so a key added in the settings
     shows up on the next visit.
   - `runSearch(api)`: trims `text`; empty → `clearSearch()`. Otherwise sets `submittedText`, empties
     `resultsBySite`, bumps a module-level generation number, and for every enabled site sets its
     status to loading and calls `api.search(site, submittedText, 1)` without awaiting the others.
     On success (generation unchanged): store results, status `done`, `hasMore`, `total`, `page: 1`.
     On failure (generation unchanged): status `failed`, `error` = `error_inner_message` when
     `isCommandError(error)` (from `#lib/utils`), else the error's message. A response for an older
     generation is dropped.
   - `loadMore(api)`: for every enabled site with status `done` and `hasMore`, request `page + 1`
     and append; the same generation check applies.
   - `toggleSite(site)`: adds or removes the id in `configuration.model_search_disabled_sites`
     (assign a new array). Nothing else is needed to save it: `src/routes/+layout.svelte` snapshots
     `configuration` and calls `updateConfiguration` 400 ms after any change. A site turned on while
     a search is active and that has no results yet is queried for the current text.
   - `clearSearch()`: resets `text`, `submittedText`, results and statuses.
   - `visibleResults()`: `mergeSearchResults` over the enabled sites' results only, in `sites`
     order. When `freeOnly` is on: keep only each card's free sources and drop a card with none
     left; `primary` is then the first remaining source with `direct_import`, else the first
     remaining source.

3. **Component** (`src/lib/components/view/model-site-search.svelte`)
   - Props: `{ api: IModelSearchApi }`. Loads the sites in `onMount`.
   - Search row: a `<form>` with `Input` (`aria-label="Search model sites"`, placeholder
     "Search model sites"), a Search `Button` (`type="submit"`), and, while a search is active, a
     "Clear" button. Submit calls `runSearch`. No debounce (Decision 7).
   - Site chips, one per site in order, each a `button` with `aria-pressed`:
     - not `usable`: disabled, text "<name> · needs API key", `title` "Add the key under Settings → Model sites";
     - loading: `Spinner`;
     - done: "<name> · <count>" (count of that site's loaded results);
     - failed: a warning icon, `title` = the error, and visible text "<name> · failed".
       Clicking toggles the site.
   - `CheckboxWithLabel` "Free only" bound to `modelSearch.freeOnly`.
   - Result grid (only while `submittedText` is set): responsive CSS grid of cards from
     `visibleResults()`, keyed by `primary.site + ":" + primary.id`. Each card:
     - thumbnail `<img src={primary.thumbnail_url} alt="" loading="lazy" referrerpolicy="no-referrer">`,
       with a neutral placeholder box when the URL is null or the image errors;
     - title (two-line clamp, full title in `title`), author, licence `Badge` when there is one, a
       "Paid" `Badge` when `!primary.free`;
     - one source chip per entry of `sources`: the site's `name`, opening that source's page;
     - action: `primary.direct_import` → an `AsyncButton` "Import" that runs
       `toast.promise(api.importResult(primary), { loading: "Downloading <title>", success: "Downloaded <title>", error: (e) => <same message rule as the chip> })`;
       otherwise a button "Open page".
   - Opening a page: the component resolves
     `getContainer().optional<IInternalBrowserApi>(IInternalBrowserApi)`; without it, "Open page"
     and the source chips are not rendered as actions. With it, and only when the URL starts with
     `https://`, call `openInternalBrowser(url)` directly, not `LinkButton`. On desktop only the
     built-in browser redirects the download into the app, so `open_links_in_external_browser` must
     not apply here. Add that as a comment. Tests register a mock api in the container.
   - Below the grid: "Load more" when any enabled site has `hasMore`; `EmptyState` "No results" when
     every enabled site is done or failed and there are no cards; a line naming the failed sites
     when all of them failed.
   - Text is rendered as text. No `{@html}` anywhere in this component.

4. **Import page** (`src/routes/import/+page.svelte`)
   - `const modelSearchApi = getContainer().optional<IModelSearchApi>(IModelSearchApi);`
   - In the `ImportStatus.Idle` branch: when `modelSearchApi` exists, render `<ModelSiteSearch api={modelSearchApi} />`
     first. While `modelSearch.submittedText` is non-empty, do not render the three existing cards,
     and switch the wrapper from the centred column (`my-auto flex h-fit flex-col gap-5`) to a
     full-size column (`flex h-full w-full flex-col gap-4 overflow-hidden p-4`) whose result area scrolls.
   - The existing cards, `model_sites` list and every other branch stay as they are.

5. **Tests** (separate subagents: one for the state module, one for the component and page)

   | Surface   | Case                                                        | Expected                                                                                                                     |
   | --------- | ----------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------- |
   | state     | `runSearch` with sites A, B (fake api)                      | both called with page 1; A's results stored while B is still pending                                                         |
   | state     | B rejects with a command error                              | A `done`, B `failed` with the inner message                                                                                  |
   | state     | second `runSearch` before the first resolves                | the first search's late results are dropped                                                                                  |
   | state     | site disabled in configuration, or not `usable`             | never queried                                                                                                                |
   | state     | `loadMore`                                                  | only sites with `hasMore` are called, with page 2; results appended                                                          |
   | state     | `toggleSite` off then on                                    | id added to / removed from `model_search_disabled_sites`; its results leave / re-enter `visibleResults()` without a new call |
   | state     | `toggleSite` on for a site that was off when the search ran | that site is queried once for the current text                                                                               |
   | state     | `freeOnly`                                                  | paid-only card hidden; card with a free and a paid source kept with the free one as `primary`                                |
   | component | submit with text                                            | `api.search` called once per enabled site; typing alone calls nothing                                                        |
   | component | result with `direct_import`                                 | "Import" calls `api.importResult` with the primary source                                                                    |
   | component | result without `direct_import`                              | "Open page" calls `openInternalBrowser` with the page URL                                                                    |
   | component | `page_url` of `javascript:alert(1)`                         | `openInternalBrowser` not called                                                                                             |
   | component | failed site                                                 | chip shows "failed" and carries the error as `title`                                                                         |
   | component | site with `usable: false`                                   | chip disabled, "needs API key"                                                                                               |
   | page      | idle, no search                                             | the existing cards render (existing tests unchanged)                                                                         |
   | page      | idle, active search                                         | results render, the existing cards do not                                                                                    |
   | page      | no `IModelSearchApi` registered                             | no search box                                                                                                                |

#### Verification

- [x] `mise exec -- pnpm exec vitest run src/lib/model_search.svelte.test.ts src/lib/components/view/model-site-search.test.ts src/routes/import/page.test.ts` passes.
- [ ] `svelte-autofixer` is clean on the `.svelte` and `.svelte.ts` files; `check` and `lint` show no error in this chunk's files.
      `check` and `lint` are clean; `svelte-autofixer` needs a manual run (the Svelte MCP was unavailable).
- [x] End to end (wave gate) in the desktop app, scratch profile: search "benchy"; the Printables and MakerWorld chips show counts while results from the first site are already on screen.
- [x] End to end (wave gate): "Import" on a Printables result creates a group named after the model (dashes and underscores as spaces), its models carry the Printables page as link and the result's tags as labels; "Import another model" returns to the same result list.
- [x] End to end (wave gate): "Open page" on a MakerWorld result opens the built-in browser on that model.
- [x] Keyboard only (wave gate): Tab reaches the search box, every chip, every card action; Enter submits.

> Verification MUST include at least one end-to-end check (not just unit tests).
> The app must be in a working state after this chunk completes.
> Native windows cannot be driven by input automation on Wayland: the end-to-end checks are run by
> the user, or by the executor on a display where it can click.

#### Files Changed Summary

```
src/lib/model_search.svelte.ts                           new: search state and actions
src/lib/model_search.svelte.test.ts                      new
src/lib/components/view/model-site-search.svelte         new: search box, site chips, result grid
src/lib/components/view/model-site-search.test.ts        new
src/routes/import/+page.svelte                           render the search in the idle state
src/routes/import/page.test.ts                           idle layout with and without an active search
```

#### Continuation Prompt

After completing this chunk, use `/clear` and paste:

> Continue implementing the Multi-Site Model Search plan from `docs/plans/multi-site-model-search.md`.
> Before starting:
>
> 1. Run `pwd && git branch --show-current`; it must show `.claude/worktrees/multi-site-search` and `feat/multi-site-search`
> 2. Run `git log --oneline -5` to see recent changes
> 3. Verify the app starts and `mise exec -- pnpm run test` passes
>    Then:
> 4. Mark Chunk 5 as complete in the progress tracker
> 5. If Chunks 4 and 6 are also complete, proceed with Chunk 7; otherwise finish the remaining Wave 3 chunk
> 6. Follow the detailed steps exactly as specified

---

### Chunk 6: Credential settings card

**Status:** Complete (feb6679e; Wave 3 gate passed 2026-12-03)
**Wave:** 3
**Estimated Context:** ~30k tokens
**Complexity:** Low

#### Scope

Files to modify:

- `src/routes/settings/+page.svelte` - "Model sites" card
- `src/routes/settings/page.test.ts` - field test

#### Prerequisites

- Chunk 3 (`SettingSection.ModelSites` and the configuration fields)

#### Detailed Steps

1. **Read first**: `src/routes/settings/+page.svelte` (the snippet that renders a settings card with
   its `CardTitle`, and the `custom_slicer_path` input as the text-field pattern),
   `src/routes/settings/page.test.ts`. A bound `configuration` field is saved by the autosave
   effect in `src/routes/+layout.svelte`; the card needs no save button.

2. **Card**, rendered under `{#if sections.includes(SettingSection.ModelSites)}` after the
   Import/Export card, title "Model sites":
   - Intro text: "Keys for the model sites the import page can search. They are stored unencrypted
     in the settings file."
   - Four fields, each `Label` + `Input` bound like `custom_slicer_path`, the three keys with
     `type="password" autocomplete="off"`, each key followed by a `LinkButton` to where it is created:

     | Label                 | Field                                 | Link                                                           |
     | --------------------- | ------------------------------------- | -------------------------------------------------------------- |
     | Thingiverse app token | `thingiverse_token`                   | `https://www.thingiverse.com/apps/create`                      |
     | MyMiniFactory API key | `myminifactory_api_key`               | `https://www.myminifactory.com/settings/developer/application` |
     | Cults3D username      | `cults3d_username` (plain text input) | —                                                              |
     | Cults3D API key       | `cults3d_api_key`                     | `https://cults3d.com/en/api/keys`                              |

   - Every `Label` has a `for` matching the input's `id`.

3. **Tests** (separate subagent): typing into the Thingiverse field sets
   `configuration.thingiverse_token`; the card is absent when the settings api's sections do not
   include `ModelSites`; the three key inputs have `type="password"`.

#### Verification

- [ ] `mise exec -- pnpm exec vitest run src/routes/settings/page.test.ts` passes; `svelte-autofixer` is clean; `check` and `lint` show no error in this chunk's files.
      `svelte-autofixer` needs a manual run (the Svelte MCP was unavailable); the rest passed.
- [x] End to end (wave gate) in the desktop app, scratch profile: enter a token, restart the app, the field still holds it and `settings.json` contains it.

> Verification MUST include at least one end-to-end check (not just unit tests).
> The app must be in a working state after this chunk completes.

#### Files Changed Summary

```
src/routes/settings/+page.svelte    "Model sites" card with the site credentials
src/routes/settings/page.test.ts    credential field tests
```

#### Continuation Prompt

After completing this chunk, use `/clear` and paste:

> Continue implementing the Multi-Site Model Search plan from `docs/plans/multi-site-model-search.md`.
> Before starting:
>
> 1. Run `pwd && git branch --show-current`; it must show `.claude/worktrees/multi-site-search` and `feat/multi-site-search`
> 2. Run `git log --oneline -5` to see recent changes
> 3. Verify the app starts and `mise exec -- pnpm run test` passes
>    Then:
> 4. Mark Chunk 6 as complete in the progress tracker
> 5. If Chunks 4 and 5 are also complete, proceed with Chunk 7; otherwise finish the remaining Wave 3 chunk
> 6. Follow the detailed steps exactly as specified

---

### Chunk 7: Thingiverse, MyMiniFactory and Cults3D providers

**Status:** Complete (d0c537c8; Wave 4 gate passed 2026-12-03)
**Wave:** 4
**Estimated Context:** ~80k tokens
**Complexity:** High

#### Scope

Files to create/modify:

- `service/src/model_search_service/{thingiverse,myminifactory,cults3d}.rs` - new
- `service/src/model_search_service.rs` - three variants, their `match` arms, `usable`

#### Prerequisites

- Chunk 4 (it edits the same dispatch file)

No credentials are available while this chunk is written. The request and response shapes come
from the API documents listed under "Evidence"; Chunk 9 checks them against the real APIs. So every
response field except the id and the title is optional, and a missing field never fails a search.

#### Detailed Steps

1. **Register the sites** (`model_search_service.rs`), after `MakerWorld`, in the order
   `Thingiverse, MyMiniFactory, Cults3d`:

   | Site          | `name`        | `home_url`                       | `credential_url`                                               | `direct_import` |
   | ------------- | ------------- | -------------------------------- | -------------------------------------------------------------- | --------------- |
   | Thingiverse   | Thingiverse   | `https://www.thingiverse.com/`   | `https://www.thingiverse.com/apps/create`                      | true            |
   | MyMiniFactory | MyMiniFactory | `https://www.myminifactory.com/` | `https://www.myminifactory.com/settings/developer/application` | false           |
   | Cults3d       | Cults3D       | `https://cults3d.com/`           | `https://cults3d.com/en/api/keys`                              | false           |
   - `usable`: rename `_configuration` to `configuration`. Thingiverse needs a non-empty
     `thingiverse_token`, MyMiniFactory a non-empty `myminifactory_api_key`, Cults3d both
     `cults3d_username` and `cults3d_api_key`; compare after `trim()`.
   - `search` arms pass the credentials: `thingiverse::search(thingiverse::API_BASE, text, page, &configuration.thingiverse_token)`,
     `myminifactory::search(myminifactory::API_BASE, text, page, &configuration.myminifactory_api_key)`,
     `cults3d::search(cults3d::API_BASE, text, page, &configuration.cults3d_username, &configuration.cults3d_api_key)`.
   - `download` arm: Thingiverse →
     `(thingiverse::files(thingiverse::API_BASE, id, &configuration.thingiverse_token).await?, thingiverse::DOWNLOAD_HOSTS)`.
   - `is_download_host` (the redirect check of the download client) also accepts
     `thingiverse::DOWNLOAD_HOSTS`.

2. **Thingiverse** (`thingiverse.rs`)
   - `pub const API_BASE: &str = "https://api.thingiverse.com";`, `pub const DOWNLOAD_HOSTS: &[&str] = &["cdn.thingiverse.com"];`
   - Search: `GET {api_base}/search/{term}` where `term` is `text` percent-encoded as one path
     segment (`percent_encoding::utf8_percent_encode(text, percent_encoding::NON_ALPHANUMERIC)`),
     query `type=things`, `page`, `per_page=20`, `sort=relevant`, header `.bearer_auth(token.trim())`.
   - Response: `{ total, hits: [...] }`. Per hit: `id` (number), `name`, `creator.name`, `thumbnail`,
     `public_url`, `license`, `tags[].name`.
   - Mapping: `page_url` = `https_url(public_url)`, falling back to `https://www.thingiverse.com/thing:{id}`;
     `free` = true; `direct_import` = true; `total` = `Some(total)`; `has_more` = `page * 20 < total`.
   - `files(api_base, id, token)`: `numeric_id(id)?`; `GET {api_base}/things/{id}/files` with the bearer
     header; the response is an array of `{ name, direct_url, download_url }`. Emit
     `RemoteFile { name, url: direct_url }` for entries that have a `direct_url`; skip the others.

3. **MyMiniFactory** (`myminifactory.rs`)
   - `pub const API_BASE: &str = "https://www.myminifactory.com";`
   - `GET {api_base}/api/v2/search` with query `q`, `page`, `per_page=20`, `key=<api key, trimmed>`.
     The key is a query parameter, which is why every send goes through `super::send_json`.
   - Response: `{ total_count, items: [...] }`. Per item: `id`, `name`, `url`, `designer.username`
     (fall back to `designer.name`), `images[]` with `is_primary` and `thumbnail.url`, `license`
     (string), `licenses[]` of `{ type, value }`, `tags` (strings).
   - Mapping: thumbnail = the `is_primary` image's `thumbnail.url`, else the first image's;
     `page_url` = `https_url(url)` (skip the item otherwise);
     `free` = no `licenses` entry with `type == "store"` and a true `value` (open point U4);
     `direct_import` = false; `has_more` = `page * 20 < total_count`.

4. **Cults3D** (`cults3d.rs`)
   - `pub const API_BASE: &str = "https://cults3d.com";`
   - `POST {api_base}/graphql` with `.basic_auth(username.trim(), Some(api_key.trim()))` and JSON
     `{ "query": …, "variables": { "query": text, "limit": 20, "offset": … } }`:
     ```graphql
     query ($query: String!, $limit: Int!, $offset: Int!) {
       creationsSearchBatch(query: $query, limit: $limit, offset: $offset) {
         total
         results {
           id
           name(locale: EN)
           shortUrl
           illustrationImageUrl
           creator {
             nick
           }
           license {
             name(locale: EN)
           }
           price(currency: USD) {
             cents
           }
           tags(locale: EN)
         }
       }
     }
     ```
   - Decode through the `GraphQlResponse<T>` helper Chunk 1 added for Printables.
   - Mapping: `page_url` = `https_url(shortUrl)` (skip otherwise); `author` = `creator.nick`;
     `thumbnail_url` = `https_url(illustrationImageUrl)`; `free` = `price.cents == 0` (a missing
     price counts as free); `direct_import` = false; `has_more` = `offset + results.len() < total`.

5. **Thingiverse download fallback (only if Chunk 9 finds U2 false)**
   - If `cdn.thingiverse.com` refuses a request without the token, `files` emits `download_url`
     instead, `DOWNLOAD_HOSTS` becomes `["api.thingiverse.com"]`, and
     `download_file_service::download_file_to` gains an optional bearer-token parameter that its
     other callers pass as `None`. Do not build this now.

6. **Tests** (separate subagent)

   | Surface                 | Case                                                     | Expected                                                                                                                                               |
   | ----------------------- | -------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
   | `thingiverse::search`   | fixture built from `thing_schema`                        | request has `Authorization: Bearer token-1`, path `/search/phone%20stand`, `type=things`, `page=2`, `per_page=20`; result mapped; `direct_import` true |
   | `thingiverse::search`   | hit with only `id` and `name`                            | result present, page `https://www.thingiverse.com/thing:{id}`                                                                                          |
   | `thingiverse::search`   | `401`                                                    | `Err("Thingiverse rejected the credentials")`                                                                                                          |
   | `thingiverse::files`    | one entry with `direct_url`, one with `direct_url: null` | one `RemoteFile`                                                                                                                                       |
   | `thingiverse::files`    | id `12abc`                                               | `Err`, zero requests                                                                                                                                   |
   | `myminifactory::search` | fixture built from the `Object` schema                   | request query has `key=key-1`; primary image wins; result mapped                                                                                       |
   | `myminifactory::search` | item with a `store` licence                              | `free` false                                                                                                                                           |
   | `myminifactory::search` | `401`                                                    | error text does not contain `key-1`                                                                                                                    |
   | `cults3d::search`       | fixture                                                  | request has the Basic header for `nick-1:key-1`; body `variables.offset` 20 on page 2; price 0 → `free` true, price 499 → `free` false                 |
   | `cults3d::search`       | `200` with `errors`                                      | `Err` with the message                                                                                                                                 |
   | `search` dispatch       | Thingiverse with an empty or blank token                 | `Err` containing `needs an API key`, zero requests                                                                                                     |
   | `sites`                 | default configuration                                    | all ten sites in the order of the Site Support Matrix; Thingiverse, MyMiniFactory, Cults3d `usable` false, the rest true                               |
   | `sites`                 | configuration with only `cults3d_api_key` set            | Cults3d `usable` false                                                                                                                                 |

   Add `#[ignore]` live tests, one per site, that read the credential from `THINGIVERSE_TOKEN`,
   `MYMINIFACTORY_API_KEY`, `CULTS3D_USERNAME` + `CULTS3D_API_KEY` and return early with a printed
   note when unset. Add one `#[ignore]` live test that needs no credential,
   `live_rejected_credentials`: each of the three sites, called with the credential `invalid`,
   returns the "rejected the credentials" error. It proves endpoint, auth scheme and error mapping
   against the real APIs.

#### Verification

- [x] `cargo test -p service model_search` passes.
- [x] End to end against the real sites, no credential needed: `cargo test -p service -- --ignored live_rejected_credentials` passes.
- [x] End to end in the desktop app (scratch profile, no keys): the three sites show "needs API key"; with a made-up Thingiverse token in the settings card, a search shows "Thingiverse rejected the credentials" on that chip and results from the other sites. (Wave 4 gate: the chip reads "Thingiverse · failed" with the warning icon, and its tooltip holds the error.)
- [x] `cargo clippy --workspace --all-targets` and `cargo fmt --all -- --check` are clean.

> Verification MUST include at least one end-to-end check (not just unit tests).
> The app must be in a working state after this chunk completes.

#### Files Changed Summary

```
service/src/model_search_service/thingiverse.rs     new: Thingiverse search and file list
service/src/model_search_service/myminifactory.rs   new: MyMiniFactory search
service/src/model_search_service/cults3d.rs         new: Cults3D search
service/src/model_search_service.rs                 register the three sites, credential checks
```

#### Continuation Prompt

After completing this chunk, use `/clear` and paste:

> Continue implementing the Multi-Site Model Search plan from `docs/plans/multi-site-model-search.md`.
> Before starting:
>
> 1. Run `pwd && git branch --show-current`; it must show `.claude/worktrees/multi-site-search` and `feat/multi-site-search`
> 2. Run `git log --oneline -5` to see recent changes
> 3. Verify `cargo test -p service model_search` passes
>    Then:
> 4. Mark Chunk 7 as complete in the progress tracker
> 5. Read the plan file and proceed with Chunk 8: Web build support (or Chunk 9 if the web build was dropped)
> 6. Follow the detailed steps exactly as specified

---

### Chunk 8: Web build support (optional)

**Status:** Complete (9aa8d7c4; Wave 5 gate passed 2026-12-03)
**Wave:** 5
**Estimated Context:** ~70k tokens
**Complexity:** Medium

Dropping this chunk ships the feature desktop-only: the web frontend registers no
`IModelSearchApi`, so the search box does not render there.

#### Scope

Files to create/modify:

- `web/src/controller/model_search_controller.rs` - three routes
- `web/src/controller.rs`, `web/src/app.rs` - registration
- `src/lib/api/web/model_search.ts` (+ `.test.ts`), `src/lib/api/web/init.ts` - web implementation
- `src/lib/api/web/internal_browser_api.ts` - open pages without `window.opener`
- `web/README.md` - config keys

#### Prerequisites

- Chunks 3 and 7

#### Detailed Steps

1. **Read first**: `web/src/controller/model_controller.rs` (router shape, `login_required!`,
   `add_model`: how it builds `ImportState::new_with_emitter(…, WebImportStateEmitter)`, calls
   `import_path`, then `generate_thumbnails_for_model_ids`), `web/src/query_bounds.rs` (how request
   values are bounded), `web/src/error.rs`, `web/src/test_support.rs`, `src/lib/api/web/web_import.ts`.

2. **Routes** (`web/src/controller/model_search_controller.rs`), nested under `/api/v1`, all inside
   `.route_layer(login_required!(Backend))`:
   - `GET /model_search/sites` → `Json(model_search_service::sites(&app_state.get_configuration()))`.
   - `GET /model_search/{site}` with `Path<ModelSite>` and `Query<{ text: String, page: u32 }>` →
     `Json(SearchPage)`. Check inline, in one small function: `text.chars().count() > 200` or
     `!(1..=50).contains(&page)` → `(StatusCode::BAD_REQUEST, "<what is out of range>")`. The helpers
     in `query_bounds.rs` are private and sized for library pages (up to 1,000,000), so they do not
     fit; that file is not touched.
   - `POST /model_search/{site}/import` with JSON `{ id, title, page_url, tags }`:
     1. Reject a `title` longer than 300 characters, more than 100 tags, a tag longer than 100
        characters, or a `page_url` that is not `https://` with `400`.
     2. `model_search_service::download(site, &id, &title, &configuration)`.
     3. `ImportState::new_with_emitter(Some(page_url), false, true, false, user.clone(), Box::new(WebImportStateEmitter {}))`,
        `source_tags = tags`, then `import_service::import_path(&download.path, …)`. `import_path`
        takes the state by value and returns the finished one: use the returned state from here on.
     4. `thumbnail_service::generate_thumbnails_for_model_ids` with the returned state's
        `all_model_ids()`, as `add_model` does.
     5. Return `Json` of the returned state's `imported_models`.
   - No rate limiter: `controller::rate_limited` is sized for unauthenticated routes (burst 10, then
     one per 5 s) and one search issues one request per site. The routes need a login, and each call
     makes one upstream request with a 10 s timeout. Say so in a comment on the router.
   - Credentials come only from the server's configuration; no route returns them. `SiteInfo` carries
     `usable`, never the key.

3. **Registration**: `pub mod model_search_controller;` in `web/src/controller.rs` (alphabetical),
   and `.merge(crate::controller::model_search_controller::router())` after the model controller in
   `web/src/app.rs`.

4. **Web frontend** (`src/lib/api/web/model_search.ts`)
   - `WebModelSearchApi implements IModelSearchApi` over `IServerRequestApi.request`:
     `GET /model_search/sites`, `GET /model_search/{site}?text=&page=` (encode with `URLSearchParams`),
     `POST /model_search/{site}/import`.
   - `importResult`: `resetImportState()`, status `ProcessingModels`, call the import route, then set
     `importState.imported_models` to the response, the counts to the number of model ids, call
     `updateSidebarState()`, status `Finished`; on failure status `Failure` with the reason, and
     rethrow so the card's toast shows it. This mirrors `WebImportApi.import`.
   - `src/lib/api/web/init.ts`: `container.addSingleton(IModelSearchApi, new WebModelSearchApi(requestApi));`
     using the request api instance that file already builds.
   - The web build keeps its configuration in the browser's `localStorage`, so the site chips'
     on/off state is per browser there; the credentials are the server's.
   - `src/lib/api/web/internal_browser_api.ts`: "Open page" now opens arbitrary result pages
     through `WebBrowserApi`, whose `window.open(url)` hands the opened page a `window.opener`
     reference to the app. Change it to `window.open(url, "_blank", "noopener,noreferrer")`.

5. **Docs** (`web/README.md`): a short "Model site search" section listing the four credential keys
   as keys of the server's config file, with a JSON example, the statement that searches are made
   by the server, and that an import runs inside one request (R14).

6. **Tests** (separate subagents: one for the controller, one for the frontend class)

   | Surface    | Case                                                                         | Expected                                                                  |
   | ---------- | ---------------------------------------------------------------------------- | ------------------------------------------------------------------------- |
   | controller | any of the three routes without a session                                    | the same refusal other protected routes give                              |
   | controller | `GET /model_search/sites` logged in, server config holds a Thingiverse token | ten sites; Thingiverse `usable` true; the body does not contain the token |
   | controller | `GET /model_search/NotASite?text=a&page=1`                                   | `4xx`, no panic                                                           |
   | controller | `text` of 201 characters; `page=51`                                          | `400`                                                                     |
   | controller | import with `page_url: "javascript:alert(1)"`                                | `400`                                                                     |
   | controller | import for `MakerWorld`                                                      | error "cannot be downloaded by the app"                                   |
   | frontend   | `search("Printables", "a b", 2)`                                             | request to `/model_search/Printables?text=a+b&page=2`                     |
   | frontend   | `importResult` success                                                       | `importState.status` is `Finished`, `imported_models` equals the response |
   | frontend   | `importResult` failure                                                       | status `Failure`, promise rejects                                         |

   Use `web/src/test_support.rs` for the logged-in requests, as `model_controller.rs` tests do.

#### Verification

- [x] `cargo test -p web model_search` passes; `mise exec -- pnpm exec vitest run src/lib/api/web/model_search.test.ts` passes.
- [x] `cargo clippy --workspace --all-targets`, `check`, `lint`, `format:check` are clean.
- [x] End to end: build the frontend with `VITE_API_PLATFORM=web`, run the `web` binary from a directory whose `www` links to that build (`APP_CONFIG_PATH` pointing at a scratch `config.json`, `SERVER_PORT`, `LOCAL_ACCOUNT_PASSWORD`), create and log in as a regular user, search "benchy" on the import page, import a Printables result, and confirm the group exists with the source link.
- [x] End to end: `curl -i <server>/api/v1/model_search/sites` without a session cookie is refused.

> Verification MUST include at least one end-to-end check (not just unit tests).
> The app must be in a working state after this chunk completes.

#### Files Changed Summary

```
web/src/controller/model_search_controller.rs   new: sites, search and import routes
web/src/controller.rs                           declare the controller
web/src/app.rs                                  merge its router
src/lib/api/web/model_search.ts                 new: web implementation
src/lib/api/web/model_search.test.ts            new
src/lib/api/web/init.ts                         register IModelSearchApi
src/lib/api/web/internal_browser_api.ts         open pages with noopener
web/README.md                                   model site search config keys
```

#### Continuation Prompt

After completing this chunk, use `/clear` and paste:

> Continue implementing the Multi-Site Model Search plan from `docs/plans/multi-site-model-search.md`.
> Before starting:
>
> 1. Run `pwd && git branch --show-current`; it must show `.claude/worktrees/multi-site-search` and `feat/multi-site-search`
> 2. Run `git log --oneline -5` to see recent changes
> 3. Verify `cargo test -p web` and `mise exec -- pnpm run test` pass
>    Then:
> 4. Mark Chunk 8 as complete in the progress tracker
> 5. Read the plan file and proceed with Chunk 9: Live verification with real credentials, reference doc
> 6. Follow the detailed steps exactly as specified

---

### Chunk 9: Live verification with real credentials, reference doc

**Status:** Not Started
**Wave:** 6
**Estimated Context:** ~50k tokens
**Complexity:** Medium

#### Scope

Files to create/modify:

- `docs/model-search.md` - reference
- `README.md` - feature mention
- Any provider file a live finding requires

#### Prerequisites

- Chunks 1–7 (and 8 if it was built)
- The user's own Thingiverse token, MyMiniFactory API key, Cults3D nick and API key. Ask for them
  as environment variables for one shell; never write them to a file in the repository, a commit,
  or this plan.

#### Detailed Steps

1. **Run every live test** with the variables set:
   `cargo test -p service model_search -- --ignored`. Fix whatever the real responses disagree with.

2. **Resolve the open points** in "Not confirmed yet", one by one, and write the outcome next to each:
   - U1: search Thingiverse with the app token.
   - U2: `curl -sS -o /dev/null -w '%{http_code}\n' <a direct_url from /things/{id}/files>` without a
     token. `200` keeps the current code; anything else → apply Chunk 7 step 5.
   - U3, U4: compare a live search response with the structs; adjust optional fields and the `free` rule.
   - U5: with the Cults key, send the search with `offset: 20`. If the API rejects the argument,
     drop it from the document and return `has_more: false`.
   - U6: resolved at the Wave 1 gate (`.3mf` works with `fileType: stl`); nothing left to do.
   - U7: leave as is unless a mapping turned up.

3. **Manual pass in the desktop app** (scratch profile, credentials entered in the settings card):
   every enabled site returns results for "benchy"; a model known to be on Printables and MakerWorld
   under the same title and author shows as one card with two sources; a Thingiverse import creates
   a group; a wrong token shows "rejected the credentials" on that chip only; with an online
   account, a Printables import lands on the remote server in a group.

4. **Reference doc** (`docs/model-search.md`): the site matrix as it ended up, how each credential is
   obtained, what "open page" means, that a direct import follows `open_slicer_on_remote_model_import`
   (R12), the dedupe rule and its limit, "Adding a site" from this plan, the sites left out and why,
   and the live-test command. Add a line to `README.md`'s feature list.

5. **Documentation pass**: grep for "Open model website", `model_sites` and any text that describes
   the import page as file-only, and update what is now incomplete.

6. **PR description** (when the user asks for the PR): include the "Deferred" list below. Deferred
   work goes in the PR description, not in an issue tracker.

#### Verification

- [ ] `cargo test -p service model_search -- --ignored` passes with all credentials set.
- [ ] Every row of "Not confirmed yet" has a recorded outcome.
- [ ] End to end: the manual pass of step 3 is complete, including one direct import per direct-import site.
- [ ] The full pre-completion checklist from "Rules for every chunk" is clean.

> Verification MUST include at least one end-to-end check (not just unit tests).
> The app must be in a working state after this chunk completes.

#### Files Changed Summary

```
docs/model-search.md   new: site matrix, credentials, dedupe rule, how to add a site
README.md              mention the multi-site search
```

#### Continuation Prompt

After completing this chunk, use `/clear` and paste:

> Finish the Multi-Site Model Search plan from `docs/plans/multi-site-model-search.md`.
> Before starting:
>
> 1. Run `pwd && git branch --show-current`; it must show `.claude/worktrees/multi-site-search` and `feat/multi-site-search`
> 2. Run `git log --oneline -10` to see recent changes
>    Then:
> 3. Mark Chunk 9 as complete in the progress tracker
> 4. Follow the Process Instructions at the end of the plan: fold what is still useful into `docs/model-search.md`, then remove the plan file

---

## Testing Strategy

### Unit Tests

- Rust, per provider: request shape (path, query, headers, body) and response mapping against a
  Wiremock server, with fixtures trimmed from real responses (keyless sites) or built from the
  site's API document (credentialed sites).
- Rust, shared: `send_json` never leaks a URL, `https_url`, `numeric_id`, `is_allowed_download_url`,
  `directory_name`, the download loop's success / partial failure / nothing importable, the
  response envelope, `sites`.
- TypeScript: `mergeSearchResults`, the desktop and web api classes, the search state module, the
  search component, the import page layout, the settings card.

### Live tests (`#[ignore]`, run on demand)

- `cargo test -p service model_search -- --ignored` hits the real sites. Keyless sites need
  nothing; credentialed ones read environment variables and skip when unset. This is the check
  that tells an API change from a code bug.

### E2E Verification

- [ ] Desktop: search "benchy", results arrive per site, a failing site does not block the others.
- [ ] Desktop: direct import from Printables and from Thingiverse creates a group with link and labels.
- [ ] Desktop: "Open page" on a MakerWorld result opens the built-in browser; downloading there imports as before.
- [ ] Desktop, online account: a direct import uploads to the remote server and appears in a group.
- [ ] Desktop: a model listed on two sites under the same title and author shows as one card.
- [ ] Web (if Chunk 8 was built): search and direct import through the server.

---

## Rollback Plan

If issues are discovered:

1. No schema or data migration exists. An older build ignores the five configuration fields when it
   reads `settings.json` (serde skips unknown keys) and drops them on its next save, so the user
   re-enters the keys after returning to a build with the feature.
2. Revert the feature's commits on `feat/multi-site-search`, or, after a merge, revert the merge
   commit. Nothing outside the files in the Wave Conflict Matrix changes.
3. To disable one misbehaving site without a release, the user turns its chip off.

---

## Deferred (for the PR description)

- "In library" badge on results whose page URL is already the link of a model (needs a link lookup in `model_db`).
- Unpacking zip-only models on direct import (R10).
- MyMiniFactory and Sketchfab downloads through an in-app OAuth login.
- Looser cross-site matching (author handle differences, file hashes) (Decision 3).
- Licence names for Nexprint and Makeronline (U7).
- A demo-mode implementation of `IModelSearchApi`.
- The sites under "Left out, and why".

---

## Review Report (2026-12-03)

Automated review of this plan against the code and the project's convention docs.
Counts: CRIT 0, HIGH 1, MED 7, LOW 7, AMB 4, PIT 2. No critical finding, so the status is Approved.
Every finding below was applied to the plan unless it says otherwise.

```
HIGH-1: Parallel waves break each other's builds and E2E runs | Rules, Waves 2 and 3 | TS chunks ran cargo and `pnpm tauri dev` beside a Rust chunk; two desktop runs collide on port 9435. [FIXED] Parallel-wave chunks run only their own language's commands; desktop checks are marked "(wave gate)" and run after the wave, one at a time ("Wave gates").
MED-1: `const fn offset` does not compile (`Ord::max` is not const) | Chunk 1 step 4 | [FIXED] `page.saturating_sub(1).saturating_mul(PAGE_SIZE)`.
MED-2: Saved file name can differ from the name the extension filter checked, so the directory import skips it silently | Chunk 1 step 5 | [FIXED] Rename a saved file without an importable extension to `RemoteFile.name`; test added.
MED-3: A 403 from a keyless site read "rejected the credentials" | Chunk 1 step 4 | [FIXED] That message only for sites with a credential; otherwise the HTTP status error.
MED-4: Host allow-list covered only the first hop; downloads had no timeout | Chunk 1 step 5, R5 | [FIXED] Download client with an allow-listed redirect policy and connect/read timeouts; `download_file_service` gets a client-taking entry point, test-first.
MED-5: A long title overflows the directory name | Chunk 1 step 5 | [FIXED] First 100 characters; test cases added.
MED-6: `query_bounds.rs` helpers do not fit and are private | Chunk 8 step 2 | [FIXED] Inline bounds check.
MED-7: A commit in a shared checkout can take the other chunk's staged files | Rules | [FIXED] Paths are named on the commit command.
LOW-1: `run_bounded` needs owned futures and returns in completion order | Chunk 1 | [FIXED] Rule added; "one of the errors".
LOW-2: The stale temp-dir reaper can remove a download that waits over 5 minutes on the import lock | R14 | Recorded as R15; existing behaviour, not changed.
LOW-3: The group name is the prettified title, not the title | US-5, Chunk 5 | [FIXED] Wording.
LOW-4: Web "Open page" gave the opened page `window.opener` | Chunk 8 | [FIXED] `noopener,noreferrer`; file added to Chunk 8.
LOW-5: `cargo test … model_search -- --ignored live_x` ORs its filters | Chunks 1, 2, 4, 7 | [FIXED] Commands corrected; rule added.
LOW-6: The R3 gate cannot fail on Tauri 2.13 (remote origins go through the ACL, capabilities list only `main`) | Chunk 1 | Kept as a one-time manual confirmation; marked as needing a clickable display.
LOW-7: NFKD left combining marks, splitting accented titles | Chunk 3 step 3 | [FIXED] Marks are stripped; test added.
AMB-1: `send_json` error mapping | Chunk 1 | [FIXED] Spelled out as three steps.
AMB-2: Where "Open page" gets the browser api | Chunk 5 | [FIXED] Resolved from the container; hidden without it.
AMB-3: "Free only" on a merged card | Chunk 5 | [FIXED] Keep free sources, drop empty cards, re-pick `primary`.
AMB-4: Which `ImportState` the web route returns | Chunk 8 | [FIXED] The one `import_path` returns.
PIT-1: Workspace clippy is pedantic + nursery; `u32` page arithmetic can overflow | Rules | [FIXED] `u64` arithmetic rule.
PIT-2: Workspace `unused_qualifications` | Rules | [FIXED] Rule added.
```

Not checked by the review: the behaviour of the third-party APIs (covered by "Evidence" and the
open points U1-U7).

---

## Process Instructions

- After completing each step, update the plan with the current status.
- Pause for user confirmation before proceeding to next step.
- Suggest the prompt for continuing to the next step.
- After the last step, make a final documentation pass. Once the plan's contents are consolidated into existing docs, remove the plan file; if no relevant docs exist, rework the plan into a reference document.

**Important**: Every prompt should verify the branch and worktree before doing any work.
