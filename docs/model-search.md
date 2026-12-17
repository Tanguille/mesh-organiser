# Model site search

The import page has one search box that queries several model sites at once. The results show up in one list with a thumbnail, title, author, site, licence and link. A model listed on more than one site gets one card. Where a site allows it, a result imports straight into the library as a group, with its source URL as the link; otherwise it opens its page.

Each site is a separate backend call (`search_model_site` on desktop, `GET /api/v1/model_search/{site}` on the web build). A site that fails or is slow never holds up the others. Each site's chip shows whether it answered, failed, or is still loading. The chips also turn a site on or off. That choice is stored in `model_search_disabled_sites` in the configuration (default `["Sketchfab"]`).

The code lives in `service/src/model_search_service.rs` (the dispatcher) and `service/src/model_search_service/<site>.rs` (one module per site). On the frontend it lives in `src/lib/model_search.svelte.ts`, `src/lib/components/view/model-site-search.svelte` and `src/lib/api/shared/model_search_api.ts`.

## Sites

The row order is the site order. It decides how results interleave and which source a merged card prefers.

| #   | Site                    | Search endpoint                                                   | Credential                      | Import                                                                   | On by default         |
| --- | ----------------------- | ----------------------------------------------------------------- | ------------------------------- | ------------------------------------------------------------------------ | --------------------- |
| 1   | Printables              | GraphQL `searchPrints2`                                           | none                            | open page: the download link needs a captcha                             | yes                   |
| 2   | MakerWorld              | `GET /api/v1/search-service/select/design2`                       | none (browser login to import)  | desktop: direct with your login in the built-in browser; web: open page  | yes                   |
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
- Nexprint and Makeronline report the licence as an integer code. The names come from the lists in each site's own web app (`license_name` in `nexprint.rs` and `makeronline.rs`; the two numberings differ). A code outside the list shows no licence.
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

- **Direct import** (Thingiverse, and MakerWorld on desktop): the card's **Import** button downloads every importable file of the model into a fresh temporary folder named after the title. It then imports that folder through the same path as a slicer deep link (`importRemoteFiles`). The result is one group named after the title, with the page URL as every model's link and the site's tags as labels. Like a deep link, this follows the **Open slicer after importing from website** setting (`open_slicer_on_remote_model_import`), so with that setting on a direct import also opens the slicer. With an online account, the folder is uploaded to the server and grouped there.
- **Open page** (every other site, and MakerWorld on the web build): the site only hands out a file in the browser, after a login or, on Printables, a captcha. The card's **Open page** button opens the model in the built-in browser. When you download there, the existing download capture imports the file. On the web build the page opens in a new tab.

Downloads only go to the site's own file hosts (`DOWNLOAD_HOSTS`) over https, and redirects to other hosts are refused. A model with no importable file but a zip gets the zip downloaded and its model files unpacked into the same group; folders inside the zip are flattened. A zip may unpack to at most 100 times its own size plus 64 MiB, and to at most 1000 model files; past that the import fails. A zip next to model files is not downloaded. A model with neither imports nothing ("No importable files"); use **Open page** for it.

### Printables downloads

Printables imported directly when this was built: on 2026-12-03 its API gave out download links without a login. On 2026-12-17 it refused them for every file tried, with `turnstile_verification_failed`. That is a Cloudflare Turnstile captcha, and the app does not work around bot protection, so Printables results open the page. Search still works.

To check again, run the download link probe under [Checking an endpoint by hand](#checking-an-endpoint-by-hand). An answer with `"ok":true` and a `link` means Printables gives out links without a captcha again, and direct import can come back.

### MakerWorld login

On desktop, a free MakerWorld result has an **Import** button. It uses the login you made in the built-in browser: the backend reads that browser's `makerworld.com` cookies (`browser_cookies` in `src-tauri/src/api/model_search_api.rs`) and sends them with one request, `GET /api/v1/design-service/instance/{instance}/f3mf?type=download`, for the 3MF of the model's default print profile. The file itself is downloaded without them. The cookies are not stored, logged or passed to the frontend.

To log in, open any MakerWorld model with the card's **MakerWorld** button and sign in on the page. When MakerWorld refuses a download (no login, its daily download limit, a captcha or bot challenge), the error says so, and the model page still works for downloading. This has not been run with a real login (open point U8). Other sites that need a login still use **Open page**.

## One card per model

`mergeSearchResults` in `src/lib/api/shared/model_search_api.ts` builds the list:

- Results are interleaved round-robin by rank: the first result of each site in site order, then the second of each, and so on. The order does not depend on which site answered first.
- Two results from **different** sites merge into one card when their title and author are equal after normalising. Normalising lowercases, strips accents and collapses punctuation. A result with no author never merges.
- The card lists every source in site order. Its primary source, used for **Import**, is the first source with direct import, otherwise the first source.
- **Free only** drops the paid sources of a card, drops cards with no free source left, and picks the primary source again.

Limit: an author who uses a different name per site ("Prusa Research" on one, "Prusa3D" on another) is not merged, and shows as two cards. A missed merge only costs an extra card, while a wrong merge would hide a model. Looser matching (fuzzy author match, or a file hash after download) is a possible follow-up.

### In library

A card shows **In library** when the page URL of one of its sources is already the link of a model in the library (`model_db::get_used_links`; trashed models don't count). Desktop asks the local database, and the web build and online accounts ask the server (`POST /api/v1/model_search/linked`). The match is exact, so a link typed by hand in another form, or a Printables slug that changed since the import, is not recognised.

## Adding a site

1. Add `service/src/model_search_service/<site>.rs` with `pub const API_BASE` and `search(api_base, text, page, <credentials>) -> Result<SearchPage, ServiceError>`. Sites with a download API also get `DOWNLOAD_HOSTS` and `files(api_base, id, <credentials>) -> Result<Vec<RemoteFile>, ServiceError>`. `api_base` is a parameter so tests can point it at a Wiremock server.
2. Send every request through `send_json(site, request)`. It strips the URL from errors, so a key in a query string never reaches the UI. Build page URLs and thumbnails with `https_url`, and parse ids with `numeric_id` before they go into a URL.
3. Add a `ModelSite` variant at the site's position in the order, then one arm in each `match` over `ModelSite`. The compiler lists them: `name`, `home_url`, `credential_url`, `direct_import`, `usable`, `search`, and `download` when the site has `files`. A site whose download needs the user's own login is also listed in `uses_browser_login`. Add any host to `is_download_host`.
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

Checked on 2026-12-03. On that date, `cargo test -p service model_search -- --ignored` passed all 11 live tests without credentials. The three credentialed ones skipped. The same command gave the same result on 2026-12-17, after the Printables test was cut down to search.

| #   | Open point                                                                                                                               | Outcome                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| --- | ---------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| U1  | Thingiverse: the app token from `thingiverse.com/apps/create` works as `Authorization: Bearer`.                                          | **Not verified: needs the user's credentials.** Check: `THINGIVERSE_TOKEN=… cargo test -p service -- --ignored live_thingiverse` passes. If it returns "Thingiverse rejected the credentials", the settings text has to ask for an OAuth access token instead.                                                                                                                                                                                                                                                                                                                                                       |
| U2  | Thingiverse: `direct_url` on `cdn.thingiverse.com` downloads without the token.                                                          | **Not verified: needs the user's credentials.** Check: take a `direct_url` from `GET https://api.thingiverse.com/things/{id}/files` (with the token), then `curl -sS -o /dev/null -w '%{http_code}\n' <direct_url>` without the token. `200` keeps the code. Anything else: emit `download_url` and send the bearer header with the download (the `ponytail:` comment on `thingiverse::files`).                                                                                                                                                                                                                      |
| U3  | Thingiverse: live search hits carry every `thing_schema` field.                                                                          | **Not verified: needs the user's credentials.** The code is already safe either way: every field except `id` and `name` is optional in the response struct. Check that the live test's first result has an author and a thumbnail.                                                                                                                                                                                                                                                                                                                                                                                   |
| U4  | MyMiniFactory: a `licenses[]` entry of type `store` with value `true` marks a paid model.                                                | **Not verified: needs the user's credentials.** Check: search a known paid model with `MYMINIFACTORY_API_KEY` set and confirm it comes back with `free: false`, while a free one comes back `true`. If not, `free` stays `true` for every result.                                                                                                                                                                                                                                                                                                                                                                    |
| U5  | Cults3D: `creationsSearchBatch` accepts `offset`.                                                                                        | **Not verified: needs the user's credentials.** Check: with `CULTS3D_USERNAME` and `CULTS3D_API_KEY` set, search page 2 (`offset: 20`) and confirm it returns results that differ from page 1. If the API rejects the argument, drop it from the query and return `has_more: false`.                                                                                                                                                                                                                                                                                                                                 |
| U6  | Printables: `fileType: stl` also fetches the 3MF/STEP/OBJ entries of `stls`.                                                             | **No longer matters: Printables results open the page (see [Printables downloads](#printables-downloads)).** It did on 2026-12-03: `getDownloadLink` for model 1779532, file 7412880 (`helmet with visor.3mf`) with `fileType: "stl"` returned `ok: true` and a `files.printables.com/…/helmet-with-visor.3mf` link. A plain `curl` of that link returned `200` and 2,969,139 bytes.                                                                                                                                                                                                                                 |
| U7  | Nexprint `licenseType` and Makeronline `license` are integer codes with no published mapping.                                            | **Resolved: both mappings are in the sites' own JavaScript.** Nexprint's enum (0–7) is in an i18n bundle, and Makeronline's list (1–8) is in the model page bundle. On 2026-12-04 four model pages per site showed the licence the code stands for (Nexprint 0, 2, 6, 7; Makeronline 1, 6, 7, 8).                                                                                                                                                                                                                                                                                                                    |
| U8  | MakerWorld: the built-in browser's cookies are enough to download, and the answer is `{name, url}` with `url` on `makerworld.bblmw.com`. | **Not verified: needs the user's MakerWorld login.** The answer shape and host come from open-source third-party clients. Checked on 2026-12-04 in the desktop app on Linux, logged out: the cookies the built-in browser set are read, including after a restart, and **Import** shows MakerWorld's "Please log in to download models." Check with a login: log in on makerworld.com in the built-in browser and press **Import** on a free MakerWorld result. If it is still refused, MakerWorld wants more than the cookies (some third-party clients send a bearer token), or its bot protection blocks the app. |

## End-to-end checks

Run on 2026-12-03 against a scratch profile (desktop) and a scratch server (web build):

| Check                                                                                  | Result                                                                                                                                                                                                                                                                                  |
| -------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Desktop: "benchy" on every keyless site                                                | Passed. Printables 20, MakerWorld 20, Creality Cloud 18, Nexprint 20, Makeronline 50, VoxelShare 20, Sketchfab 20.                                                                                                                                                                      |
| Desktop: a wrong Thingiverse token                                                     | Passed. Only the Thingiverse chip failed, with "Thingiverse rejected the credentials". The other sites still answered.                                                                                                                                                                  |
| Desktop: one card for a model on Printables and MakerWorld                             | Passed. "Benchy Glass Shower Towel Hook" by "Valeria Momo & Mattia" showed as one card with Printables, MakerWorld and Creality Cloud as sources.                                                                                                                                       |
| Desktop: Printables direct import                                                      | Passed on 2026-12-03, removed since: refused on 2026-12-17 (see [Printables downloads](#printables-downloads)). "3D BENCHY" became group "3D BENCHY" with the Printables page as link and labels `boat`, `test`, `benchy`, `testmodel`. "Import another model" kept the search results. |
| Desktop: **Open page** on a MakerWorld result                                          | Passed. The built-in browser opened the model page.                                                                                                                                                                                                                                     |
| Web: search and Printables direct import through the server                            | Search passed, with the same merge as on desktop. The import passed on 2026-12-03 and is removed since, as on desktop; it created group "Benchy Glass Shower Towel Hook" with its link and labels on the server.                                                                        |
| Desktop: Thingiverse direct import                                                     | **Needs a manual run:** needs a Thingiverse token.                                                                                                                                                                                                                                      |
| Desktop: MyMiniFactory and Cults3D searches                                            | **Needs a manual run:** need their keys.                                                                                                                                                                                                                                                |
| Desktop: downloading from the MakerWorld page imports the file                         | **Needs a manual run:** needs a MakerWorld login.                                                                                                                                                                                                                                       |
| Desktop, online account: a Thingiverse direct import lands on the server in a group    | **Needs a manual run:** needs an online account login and a Thingiverse token.                                                                                                                                                                                                          |
| Desktop: downloading from the Printables page opened by **Open page** imports the file | **Needs a manual run:** needs a download by hand on the page.                                                                                                                                                                                                                           |

## Checking an endpoint by hand

When a live test fails, these show what the site returns today. They are the probes the site table is based on (2026-12-03; the Printables download link 2026-12-17):

```bash
# Printables: search works; the download link answers 200 with "ok":false and turnstile_verification_failed
curl -sS -X POST https://api.printables.com/graphql/ -H 'content-type: application/json' --data \
 '{"query":"query($q:String!){ result: searchPrints2(query:$q, limit:2, offset:0){ totalCount items { id name slug user { publicUsername } license { name } tags { name } } } }","variables":{"q":"benchy"}}'
curl -sS -X POST https://api.printables.com/graphql/ -H 'content-type: application/json' --data \
 '{"query":"mutation($id:ID!,$printId:ID!,$fileType:DownloadFileTypeEnum!,$source:DownloadSourceEnum!){ getDownloadLink(id:$id, printId:$printId, fileType:$fileType, source:$source){ ok errors { field messages } output { link } } }","variables":{"id":"49068","printId":"3161","fileType":"stl","source":"model_detail"}}'

# MakerWorld: search works; the download answers 403 "Please log in to download models."
curl -sS 'https://makerworld.com/api/v1/search-service/select/design2?keyword=dragon&limit=2&offset=20'
curl -sS 'https://makerworld.com/api/v1/design-service/instance/3317575/f3mf?type=download'

# Credentialed sites without a credential: the error body names the scheme
curl -sS 'https://api.thingiverse.com/search/benchy?type=things&per_page=3'                # 401 NO_TOKEN_PROVIDED
curl -sS 'https://www.myminifactory.com/api/v2/search?q=benchy&per_page=3&key=xxxx'      # 401 Invalid API key
curl -sS -X POST https://cults3d.com/graphql -H 'content-type: application/json' --data '{"query":"{ __typename }"}'  # 401 HTTP Basic

# Creality Cloud, Nexprint, Makeronline (page size fixed at 50), VoxelShare (no total), Sketchfab (cursor is an offset)
curl -sS -X POST 'https://admin.crealitycloud.com/api/cxy/smart_search/v1/model' -H 'Content-Type: application/json' --data '{"page":2,"pageSize":2,"keyword":"benchy"}'
curl -sS 'https://www.nexprint.com/gateway/api/v1/model-library-server/model-base-info/search?keyword=benchy&pageNo=2&pageSize=2'
curl -sS -X POST 'https://www.makeronline.com/api/search/model/v2.8' -H 'Content-Type: application/json' --data '{"keyword":"benchy","page":2,"print_type":0}'
curl -sS -X POST 'https://api.voxelshare.com/api/v3/model/search/models' -H 'Content-Type: application/json' --data '{"keyword":"benchy","pageNumber":2,"pageSize":2}'
curl -sS 'https://api.sketchfab.com/v3/search?type=models&q=benchy&downloadable=true&count=2&cursor=20'
```

API documents for the sites with a published API:

- Thingiverse: <https://www.thingiverse.com/swagger/docs/openapi.yaml> and <https://www.thingiverse.com/developers/getting-started> (300 requests per 5 minutes; an unapproved app is capped at 10 users).
- MyMiniFactory: <https://myminifactory.github.io/api-documentation/myminifactory-api.yaml> (`archive_download_url` and `File.download_url` are "Available ONLY with Oauth connected User. Not with API key.").
- Cults3D: the official docs sit behind a Cloudflare challenge. The query shape comes from the Cults developer's gist <https://gist.github.com/sunny/07db54478ac030bd277c19cfe734648b>.
- Sketchfab: <https://docs.sketchfab.com/data-api/v3/swagger.json>.

## Known limits

- Eight of the ten endpoints are the sites' own and undocumented, so they can change. Each site fails alone, and the live tests tell an API change from a code bug.
- Thumbnails load straight from each site's CDN, so those hosts see the user's IP address on a search, as when browsing the site. The images use `referrerpolicy="no-referrer"`.
- VoxelShare mirrors models from other sites. A mirror merges with the original only when title and author match; otherwise it is a second card.
- A direct import waits on the import lock behind any running import. Temporary folders untouched for 5 minutes are reaped, so a download that waits longer than that fails with a missing-path error rather than importing part of a model. This is the same for every deep-link download.
- On the web build, a direct import downloads and imports inside one request, so a large model can outlast a reverse proxy's timeout (see [web/README.md](../web/README.md#model-site-search)).
- Credentials sit in the configuration, not the OS keychain: a keychain would need a new dependency, and the web server needs a file anyway. Only the `main` window can call `get_configuration`; the built-in browser window that loads third-party pages cannot.
- Licences: Thingiverse asks apps to respect licences and not redistribute, and MyMiniFactory asks apps to link to the object page. The card shows the licence and links to the page, and every imported model keeps the page URL as its link.

## Deferred

- Direct import for the other sites that only let a logged-in user download (MyMiniFactory, Creality Cloud, Nexprint, Makeronline, VoxelShare), the way MakerWorld does it, once MakerWorld's is verified (U8). Sketchfab downloads are glTF/USDZ, which the app cannot import.
- Looser cross-site matching (author name differences, file hashes).
- A demo-mode implementation of `IModelSearchApi`.
- The sites under "Sites left out".
