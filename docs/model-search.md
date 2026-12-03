# Model site search

The import page has one search box that queries several model sites at once. The results show up in one list with a thumbnail, title, author, site, licence and link. A model listed on more than one site gets one card. Clicking a result imports it into the library as a group, with its source URL as the link.

Each site is a separate backend call (`search_model_site` on desktop, `GET /api/v1/model_search/{site}` on the web build). A site that fails or is slow never holds up the others. Each site's chip shows whether it answered, failed, or is still loading. The chips also turn a site on or off. That choice is stored in `model_search_disabled_sites` in the configuration (default `["Sketchfab"]`).

The code lives in `service/src/model_search_service.rs` (the dispatcher) and `service/src/model_search_service/<site>.rs` (one module per site). On the frontend it lives in `src/lib/model_search.svelte.ts`, `src/lib/components/view/model-site-search.svelte` and `src/lib/api/shared/model_search_api.ts`.

## Sites

The row order is the site order. It decides how results interleave and which source a merged card prefers.

| #   | Site                    | Search endpoint                                                   | Credential                      | Import                                                                   | On by default         |
| --- | ----------------------- | ----------------------------------------------------------------- | ------------------------------- | ------------------------------------------------------------------------ | --------------------- |
| 1   | Printables              | GraphQL `searchPrints2`                                           | none                            | direct: `getDownloadLink` → `files.printables.com`                       | yes                   |
| 2   | MakerWorld              | `GET /api/v1/search-service/select/design2`                       | none                            | open page: downloads need a login                                        | yes                   |
| 3   | Thingiverse             | `GET /search/{term}?type=things`                                  | app token (`Bearer`)            | direct: `GET /things/{id}/files` → `direct_url` on `cdn.thingiverse.com` | when a token is set   |
| 4   | MyMiniFactory           | `GET /api/v2/search?q=`                                           | API key (`?key=`)               | open page: download URLs are OAuth-only                                  | when a key is set     |
| 5   | Cults3D                 | GraphQL `creationsSearchBatch`                                    | HTTP Basic (username + API key) | open page: the API is metadata only                                      | when both are set     |
| 6   | Creality Cloud          | `POST /api/cxy/smart_search/v1/model`                             | none                            | open page: downloads need a login                                        | yes                   |
| 7   | Nexprint (Elegoo)       | `GET /gateway/api/v1/model-library-server/model-base-info/search` | none                            | open page: no file URL without a login                                   | yes                   |
| 8   | Makeronline (Anycubic)  | `POST /api/search/model/v2.8`                                     | none                            | open page: the download URL needs a login                                | yes                   |
| 9   | VoxelShare (Flashforge) | `POST /api/v3/model/search/models`                                | none                            | open page: no file endpoint without a login                              | yes                   |
| 10  | Sketchfab               | `GET /v3/search?type=models&downloadable=true`                    | none                            | open page: downloads are glTF/USDZ, which the app cannot import          | no (not a print site) |

Notes per site:

- The app asks every site for 20 results per page (`PAGE_SIZE`). Makeronline always returns 50.
- VoxelShare and Sketchfab report no total. VoxelShare assumes there is another page when a page comes back full. Sketchfab uses its `next` cursor.
- Nexprint and Makeronline report the licence as an integer code with no published mapping, so their cards show no licence. The page link shows it.
- Every request sends `User-Agent: mesh-organiser/<version>`, and only when the user submits a search. There is no search-as-you-type, so third-party rate limits are respected. Thingiverse allows 300 requests per 5 minutes.

### Credentials

The keys are set in **Settings → Model sites** on desktop, or in the server's `config.json` on the web build (see [web/README.md](../web/README.md#model-site-search)). They are stored unencrypted in the settings file. A site whose key is missing shows a disabled "needs API key" chip that points to the settings.

| Site          | Configuration fields                  | Where to get it                                                                                                                                              |
| ------------- | ------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Thingiverse   | `thingiverse_token`                   | Create an app at <https://www.thingiverse.com/apps/create> and copy its app token. An unapproved app is limited to 10 users, which is fine for your own use. |
| MyMiniFactory | `myminifactory_api_key`               | Create an application at <https://www.myminifactory.com/settings/developer/application> and copy its API key.                                                |
| Cults3D       | `cults3d_username`, `cults3d_api_key` | Your Cults3D username, plus a key from <https://cults3d.com/en/api/keys>.                                                                                    |

When a site turns a key down, only that site's chip fails, with "{site} rejected the credentials".

## Direct import and open page

- **Direct import** (Printables, Thingiverse): the card's **Import** button downloads every importable file of the model into a fresh temporary folder named after the title. It then imports that folder through the same path as a slicer deep link (`importRemoteFiles`). The result is one group named after the title, with the page URL as every model's link and the site's tags as labels. Like a deep link, this follows the **Open slicer after importing from website** setting (`open_slicer_on_remote_model_import`), so with that setting on a direct import also opens the slicer. With an online account, the folder is uploaded to the server and grouped there.
- **Open page** (every other site): the site only lets a logged-in browser download. The card's **Open page** button opens the model in the built-in browser. When you download there, the existing download capture imports the file. On the web build the page opens in a new tab.

Downloads only go to the site's own file hosts (`DOWNLOAD_HOSTS`) over https, and redirects to other hosts are refused. A model whose only files are archives imports nothing ("No importable files"), because a folder import skips zips. Use **Open page** for those.

## One card per model

`mergeSearchResults` in `src/lib/api/shared/model_search_api.ts` builds the list:

- Results are interleaved round-robin by rank: the first result of each site in site order, then the second of each, and so on. The order does not depend on which site answered first.
- Two results from **different** sites merge into one card when their title and author are equal after normalising. Normalising lowercases, strips accents and collapses punctuation. A result with no author never merges.
- The card lists every source in site order. Its primary source, used for **Import**, is the first source with direct import, otherwise the first source.
- **Free only** drops the paid sources of a card, drops cards with no free source left, and picks the primary source again.

Limit: an author who uses a different name per site ("Prusa Research" on one, "Prusa3D" on another) is not merged, and shows as two cards. A missed merge only costs an extra card, while a wrong merge would hide a model. Looser matching (fuzzy author match, or a file hash after download) is a possible follow-up.

## Adding a site

1. Add `service/src/model_search_service/<site>.rs` with `pub const API_BASE` and `search(api_base, text, page, <credentials>) -> Result<SearchPage, ServiceError>`. Sites with a download API also get `DOWNLOAD_HOSTS` and `files(api_base, id, <credentials>) -> Result<Vec<RemoteFile>, ServiceError>`. `api_base` is a parameter so tests can point it at a Wiremock server.
2. Send every request through `send_json(site, request)`. It strips the URL from errors, so a key in a query string never reaches the UI. Build page URLs and thumbnails with `https_url`, and parse ids with `numeric_id` before they go into a URL.
3. Add a `ModelSite` variant at the site's position in the order, then one arm in each `match` over `ModelSite`. The compiler lists them: `name`, `home_url`, `credential_url`, `direct_import`, `usable`, `search`, and `download` when the site has `files`. Add any host to `is_download_host`.
4. A credential is a new `Configuration` field (Rust `service/src/configuration.rs` and TypeScript `src/lib/api/shared/settings_api.ts`), plus a field in the settings card.
5. Write Wiremock tests with a fixture cut from a real response, and one `#[ignore]` live test. A live test that needs a credential reads an environment variable and skips when it is unset.

The site's id everywhere (JSON, `model_search_disabled_sites`, the web route) is the variant name, for example `"Cults3d"` or `"CrealityCloud"`. The frontend needs no change for a new site.

## Sites left out

| Site                                                          | What a plain client gets                                                    | Reason                                                     |
| ------------------------------------------------------------- | --------------------------------------------------------------------------- | ---------------------------------------------------------- |
| Thangs, Yeggi, STLFinder, CGTrader, Free3D, makerworld.com.cn | `403`/`202` challenge page                                                  | Behind a bot challenge, which the app does not work around |
| GrabCAD                                                       | `403` unless the client claims to be a browser                              | Rejects non-browser clients                                |
| Pinshape, YouMagine                                           | HTML only, also with `Accept: application/json`                             | No JSON, and the app does not scrape HTML                  |
| NIH 3D                                                        | Works only through a Next.js server action whose id changes on every deploy | Would break on each of their releases                      |
| Instructables                                                 | `401` without the site's own embedded search key                            | Needs a key that is not ours, and is not a model site      |
| 3D Warehouse, Smithsonian 3D                                  | JSON search works                                                           | GLB/SKP only; the app imports STL, 3MF, OBJ, STEP, G-code  |
| Wikifactory                                                   | Open GraphQL, but "benchy" returns one hit with no data                     | Index too thin to be useful                                |
| Gambody, Fab365, STLFlix                                      | not probed                                                                  | Paid-only                                                  |

## Live tests

Each site has an `#[ignore]` test that calls the real site. A failing live test with green unit tests means the site changed its API.

```bash
# every site
cargo test -p service model_search -- --ignored
# one site (a second name filter after `--` is OR-ed with the first, so do not combine them)
cargo test -p service -- --ignored live_printables
```

Thingiverse, MyMiniFactory and Cults3D read `THINGIVERSE_TOKEN`, `MYMINIFACTORY_API_KEY`, and `CULTS3D_USERNAME` with `CULTS3D_API_KEY`. Without them they print "… is not set; skipping" and pass. Set them for one shell only, and never in a file in the repository. `live_rejected_credentials` needs no key: it checks that each of the three sites turns a bad key down with "{site} rejected the credentials".

## Open points

Checked on 2026-12-03. On that date, `cargo test -p service model_search -- --ignored` passed all 11 live tests without credentials. The three credentialed ones skipped.

| #   | Open point                                                                                      | Outcome                                                                                                                                                                                                                                                                                                                                                                                         |
| --- | ----------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| U1  | Thingiverse: the app token from `thingiverse.com/apps/create` works as `Authorization: Bearer`. | **Not verified: needs the user's credentials.** Check: `THINGIVERSE_TOKEN=… cargo test -p service -- --ignored live_thingiverse` passes. If it returns "Thingiverse rejected the credentials", the settings text has to ask for an OAuth access token instead.                                                                                                                                  |
| U2  | Thingiverse: `direct_url` on `cdn.thingiverse.com` downloads without the token.                 | **Not verified: needs the user's credentials.** Check: take a `direct_url` from `GET https://api.thingiverse.com/things/{id}/files` (with the token), then `curl -sS -o /dev/null -w '%{http_code}\n' <direct_url>` without the token. `200` keeps the code. Anything else: emit `download_url` and send the bearer header with the download (the `ponytail:` comment on `thingiverse::files`). |
| U3  | Thingiverse: live search hits carry every `thing_schema` field.                                 | **Not verified: needs the user's credentials.** The code is already safe either way: every field except `id` and `name` is optional in the response struct. Check that the live test's first result has an author, a thumbnail and an https page URL.                                                                                                                                           |
| U4  | MyMiniFactory: a `licenses[]` entry of type `store` with value `true` marks a paid model.       | **Not verified: needs the user's credentials.** Check: search a known paid model with `MYMINIFACTORY_API_KEY` set and confirm it comes back with `free: false`, while a free one comes back `true`. If not, `free` stays `true` for every result.                                                                                                                                               |
| U5  | Cults3D: `creationsSearchBatch` accepts `offset`.                                               | **Not verified: needs the user's credentials.** Check: with `CULTS3D_USERNAME` and `CULTS3D_API_KEY` set, search page 2 (`offset: 20`) and confirm it returns results that differ from page 1. If the API rejects the argument, drop it from the query and return `has_more: false`.                                                                                                            |
| U6  | Printables: `fileType: stl` also fetches the 3MF/STEP/OBJ entries of `stls`.                    | **Resolved: yes.** `getDownloadLink` for model 1779532, file 7412880 (`helmet with visor.3mf`) with `fileType: "stl"` returned `ok: true` and a `files.printables.com/…/helmet-with-visor.3mf` link. A plain `curl` of that link returned `200` and 2,969,139 bytes. First checked at the Wave 1 gate and checked again on 2026-12-03.                                                          |
| U7  | Nexprint `licenseType` and Makeronline `license` are integer codes with no published mapping.   | **Not verified: needs a manual comparison with the model pages (both sites are keyless).** No mapping turned up, so those two sites show no licence on the card, and the page link shows it. Check: for a few results of each site, compare the code with the licence the model page displays, and map the codes that agree.                                                                    |

Still to do by hand (desktop app, scratch profile, credentials in the settings card):

- Every enabled site returns results for "benchy".
- A model on Printables and MakerWorld under the same title and author shows as one card.
- A Thingiverse import creates a group.
- A wrong token fails only that site's chip.
- With an online account, a Printables import lands on the server in a group.
