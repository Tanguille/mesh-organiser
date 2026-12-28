# Elementary UX Implementation Plan

> **For agentic workers:** Use `superpowers:executing-plans` to implement this plan task by task. A separate test agent owns tests for each surface, as required by AGENTS.md. Update the checkboxes and evidence after each step.

**Goal:** Make everyday model selection, deletion, organization, navigation, and recovery work consistently with mouse and keyboard.

**Architecture:** Extend the existing selection helper, model/group editors, custom internal drag system, and injected APIs. Reuse soft deletion, labels, groups, and the existing group listing API. Do not add dependencies, a parallel folder hierarchy, or a generic command framework.

**Tech stack:** Svelte 5, TypeScript, bits-ui components, Vitest and Testing Library; existing Tauri/web/demo API implementations.

**Request:** “We are missing many crucial elementary UX features. I can't use the delete button to delete models for example, I can't drag things into folders etc, let astra do a thorough sweep and let it create a plan to fix this which you execute.”

## Branch and worktree

- Audit performed on `main`, commit `3bf3505a`, in `/home/tanguille/Documents/PriveProjecten/mesh-organiser`.
- Implementation branch: `feat/ux-essentials`, in `/home/tanguille/Documents/PriveProjecten/mesh-organiser` (the audit checkout, which had no unrelated changes).
- Before every work step, verify `pwd`, `git branch --show-current`, `git worktree list`, and `git status --short`.
- The lead agent completed `git pull` and `git status` before this document was written. Repeat before making changes in a newly selected checkout.
- When creating a worktree, copy `.mcp.json`, `.env`, `Codex.local.md`, `.vscode/`, and `.Codex/` when present; do not print secrets.
- Do not push or make a draft PR ready. Neither action is requested.

## Process Instructions

- After completing each step, update the plan with the current status.
- Pause for user confirmation before proceeding to next step.
- Suggest the prompt for continuing to the next step.
- After the last step, make a final documentation pass. Once the contents of the plan have been consolidated into existing documentation, the plan file can be removed. If there is no relevant existing documentation, the plan should be reworked into a reference document.

The user subsequently instructed “Keep implementing all steps”, authorizing continuous execution without pausing between steps for confirmation.

## Scope and behavior decisions

- “Delete” means **Move to trash**, using `IModelApi.deleteModels`; never permanent file deletion. Recovery already exists on `/trash`.
- Existing **groups** are exclusive model membership; existing hierarchical **labels** are additive tags. Support drops onto both, with copy that says “Move to group” or “Add label.” Neither operation moves source files on disk.
- The audit cannot establish whether “folders” meant groups, sidebar labels, or filesystem directories. Implement the first two existing concepts; filesystem move/export semantics require clarification and are not inferred.
- Keyboard shortcuts act only within the active model/group selection surface. Inputs, textareas, selects, contenteditable elements, open menus/dialogs, read-only shares, and repeated destructive keydown events must remain safe.
- Ctrl/Cmd+A selects **currently loaded results**, announced as such; do not silently fetch/select an entire library. Existing group-page “all models” behavior remains distinct and must obey active filters.
- Keep single-click preview. Enter and double-click open a real group. Space selects/toggles. F2 enters the existing name editor for one model or real group and focuses/selects its name. Escape cancels dragging first, then closes/clears the active selection.
- All destructive/move actions snapshot their target models before awaiting. UI reconciliation uses those ids even if selection changes during the request.
- Apply visible mutations after API success, keep failed items selectable, and report action-specific failure. A sidebar-refresh failure must not make a successful model mutation appear undone.

## Audit findings

These are code-confirmed findings, not claims of completed desktop/browser interaction tests. Paths refer to the audited commit.

| Priority | Confirmed gap                                                | Evidence and user impact                                                                                                                                                                                                                                                                                   |
| -------- | ------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| P1       | Delete key and ordinary collection shortcuts are absent      | `src/lib/utils.ts:245` handles only Enter/Space; `view/grid-selection.svelte.ts:125` delegates to it. No Delete, select-all, clear-selection, or arrow navigation exists in the model/group grids.                                                                                                         |
| P1       | Trash is unnecessarily hidden                                | `edit/model.svelte:290-326` exposes Move to trash only after enabling edit mode and opening ellipsis. `view/right-click-models.svelte` has no delete action. The backend already safely trashes/restores models (`service/src/export_service.rs:322`, shared model API).                                   |
| P1       | Existing internal drops are narrow and fragile               | `view/drag-selected-models-root.svelte:24-45` supports only labels and rejects SVG/path targets with `instanceof HTMLElement`. `view/drag-selected-models.svelte:43` stops dragging before the root sees a bubbling in-grid mouseup. No cancel-on-Escape/window blur and no destination highlight.         |
| P1       | No way to move one model to an arbitrary existing group      | `edit/model.svelte:186-206` offers only ungroup/new group. `edit/multi-model.svelte:54-59` derives destinations only from already-selected models' groups, excluding all other destinations. `IGroupApi.addModelsToGroup` and `getAllGroups` already exist.                                                |
| P1       | Search can leave hidden models selected                      | `view/model-grid.svelte:51-63` replaces loaded rows without clearing/pruning selection. Bulk actions can still operate on an invisible old selection.                                                                                                                                                      |
| P1       | Successful deletion can remove the wrong displayed selection | Editors await the API then call parameterless callbacks (`edit/model.svelte:147`, `edit/multi-model.svelte:191`); grid callbacks read the current selection (`view/model-grid.svelte:71`, `view/group-grid.svelte:158`). Switching selection while a request is pending produces incorrect reconciliation. |
| P1       | Deleted/filtered models can remain in bulk-action data       | `view/model-grid.svelte:84` removes only `loadedModels`; `allModels` remains stale. Search resets only loaded rows, while default bulk editor uses `allModelsWithFallback`. Predefined streams retain their backing arrays after local deletion and can reintroduce rows on another search/sort.           |
| P1       | A transient load failure can permanently stall the grid      | Both `view/model-grid.svelte:40-57` and `view/group-grid.svelte:72-89` set busy before awaiting and never reset it on rejection; reset then waits forever. There is no results loading/error/retry UI.                                                                                                     |
| P1       | Failed async actions stay disabled                           | `ui/button/async-button.svelte:12-15` restores active only on successful completion. Open/download/browser actions cannot be retried after failure.                                                                                                                                                        |
| P2       | Shift ranges stop working after the first range              | `view/grid-selection.svelte.ts:67` permits a range only when exactly one item is selected. There is no persistent range anchor. Every option is a tab stop and lacks an owning listbox role.                                                                                                               |
| P2       | Group navigation can show the previous group                 | `view/group-page.svelte:24` fetches only on mount even though the route updates its group id prop. A same-route parameter change does not necessarily remount the component. Ungrouping on `/group/[slug]` has no navigation callback.                                                                     |
| P2       | Group cards do not open through ordinary activation          | No group double-click handler exists; Enter only selects. “View models” is conditional on more than one member.                                                                                                                                                                                            |
| P2       | Visible controls lack names and capability consistency       | Grid checkboxes lack accessible names; model icon buttons/toggles lack labels; search has only placeholder text. Context menu always shows Open in folder/slicer even when their injected APIs are absent, so items can do nothing.                                                                        |
| P2       | No actionable empty-results state                            | Main model/group results render an empty region when no results exist; “No model/group selected” describes the detail pane, not whether the library is empty, filtered, loading, or failed.                                                                                                                |

Positive foundations: reusable grid selection, Ctrl/Cmd click and initial Shift range already exist; backend soft-trash and restore already exist; Tauri, web, and demo implement group assignment; current import page and trash page provide useful loading/error patterns; sidebar labels already carry drop target attributes. Native OS file import already listens to `tauri://drag-drop` in `api/tauri/tauri_import.ts` and must remain intact.

## Step 0 — Audit the existing workflows

**Status:** Complete: source audit and implementation plan only.

- [x] Verified the checkout path, branch, worktree list, clean starting status, and updated base commit `3bf3505a`.
- [x] Traced model/group selection, editors, context menus, custom drag source/root, sidebar targets, group navigation, trash recovery, and import handling.
- [x] Checked shared API contracts and Tauri/web/demo group implementations; checked the service soft-delete path and native drag-drop import listener.
- [x] Inspected existing grid, drag, import, and trash testing patterns and documented the missing regression cases.
- [x] Wrote prioritized implementation steps and explicit acceptance criteria. No product code was changed and no implementation tests were run during the audit.

**Evidence:** Source paths and audited behavior are listed in the findings table. The startup checkout was `main@f399451f`; the lead agent fast-forwarded it to `main@3bf3505a` during the audit, and the final branch/head were reverified before saving this plan. Product code touched by this audit was unchanged by that update.

**Continue prompt:** “Verify the branch/worktree and execute step 1 of docs/ux-essentials-plan.md.”

## Step 1 — Make collection state and async actions reliable

**Status:** Complete.

**Files:** `src/lib/components/view/model-grid.svelte`, `group-grid.svelte`, `group-page.svelte`; `src/lib/components/edit/model.svelte`, `multi-model.svelte`, `group.svelte`; `src/lib/components/ui/button/async-button.svelte`; affected callbacks in `src/routes/group/[slug]/+page.svelte` and `src/routes/import/+page.svelte`; `src/lib/api/shared/model_api.ts` only if the existing predefined stream needs a narrow way to remove members.

- [x] Dedicated test agent: explain stale-selection and failed-request regressions, list cases, then extend `view/grids.test.ts`, `edit/model.test.ts` and new focused tests for group-page and async-button. Keep one test surface per agent.
- [x] Capture current successful behavior and run the baseline; add failing tests for rejected fetch/action, changing selection while delete is pending, filtering with selection, deletion followed by search/sort, and group-id changes.
- [x] Release busy state in `finally`; use request generations so stale results cannot overwrite newer filters/routes. Provide a retry that regenerates a failed stream, since a rejected async generator is finished. Avoid repeatedly auto-retrying failures on the one-second scroll poll.
- [x] Change deletion/group-removal callbacks to carry the captured affected models/group. Reconcile loaded rows, bulk caches, selection, and predefined source membership using those ids. Do not hide newly selected models because a previous request completed.
- [x] Clear selection when filtering changes; ensure default bulk actions operate only on active results. Reset any editor-local deleted state when its model changes.
- [x] Make GroupPage react to the group id with stale-response protection; navigate to Groups after the current group is ungrouped. Keep import-page callbacks working.
- [x] Restore AsyncButton availability after both success and failure while preserving rejection reporting.
- [x] Verify tests and `pnpm run check`; record evidence and update status.

**Acceptance:** A failed fetch can be retried; typing another search never hangs. Deleting A while selecting B removes A only. A trashed item does not return after sort/search or remain in bulk operations. Editing B does not show A's “moved to trash” state. Navigating between two group ids displays the correct current group.

**Evidence:** Frontend checks passed: 373 tests across 52 files, Svelte check with zero diagnostics, oxlint, and oxfmt. Focused tests covered failed loads and retry, changed routes and late responses, deletion and selection races, partial ungrouping, predefined list recreation and paging, stale bulk results, and unloaded group members. New guards were observed failing before fixes or through temporary mutations; changes were restored. Svelte MCP autofixer was unavailable. Aikido scan could not authenticate because the environment has no accessible keychain or API key. Native desktop interaction was not exercised.

**Continue prompt:** “Verify the branch/worktree and execute step 2 of docs/ux-essentials-plan.md.”

## Step 2 — Expose safe trash actions consistently

**Status:** Implemented and covered by focused tests.

**Files:** `view/model-grid-inner.svelte`, `model-grid.svelte`, `group-grid.svelte`, `right-click-models.svelte`, `grid-selection.svelte.ts`; `edit/model.svelte`, `multi-model.svelte`; one small shared model-action helper only if needed to avoid duplicating API/error/busy logic across these callers.

- [x] Test agent extends grid/editor tests and adds context-menu integration cases: one/many selections, repeated Delete, editable target, read-only mode, pending/failing request, and split-grid sub-selection.
- [x] Add Delete handling to the active collection using the same trash action as the context menu and editor. Capture affected models once, prevent duplicate in-flight execution, and never use permanent deletion.
- [x] Add “Move to trash” to model context menus and an accessible action in the selection editor without requiring edit mode. Apply it only to explicitly selected models; keep group and ungroup actions separate.
- [x] Show success and actionable error feedback; a “View trash” toast action is sufficient for recovery using the existing route. Do not build an undo history.
- [x] Disable/hide mutation actions in read-only shares and require nonempty selections. Do not intercept Delete while typing or operating another interactive widget.
- [x] Verify targeted tests and `pnpm run check`; record evidence and update status.

**Acceptance:** Select a model and press Delete or choose its context action: it disappears and is recoverable in Trash. Selecting two models trashes exactly two. Typing Delete in the name/search field never trashes anything. Failure leaves rows available and the action usable. Group split-view deletes only the selected subset.

**Continue prompt:** “Verify the branch/worktree and execute step 3 of docs/ux-essentials-plan.md.”

## Step 3 — Add ordinary keyboard selection and activation

**Status:** Implemented and covered by focused tests.

**Files:** `view/grid-selection.svelte.ts`, `model-grid-inner.svelte`, `group-grid.svelte`, `selection-panel.svelte`; model/group editors for F2 name focus; `src/lib/utils.ts` only where its other resource-grid caller must remain compatible.

- [x] Test agent adds range-anchor, Ctrl/Cmd+A, Escape, Arrow keys, Home/End, Space, group Enter/double-click, and F2 cases to grid tests or a focused selection harness.
- [x] Keep an id-based range anchor across repeated Shift interactions; prune it when its item leaves the collection. Preserve existing additive Ctrl/Cmd click behavior.
- [x] Add Ctrl/Cmd+A for loaded items, Escape clear/close, Home/End, and keyboard traversal with roving focus. For wrapped visual grids, calculate vertical destinations from rendered positions; list mode advances one row. Shift extends from the anchor.
- [x] Add a labelled multiselect listbox owner and item checkbox labels. Keyboard focus must remain visible and return to the next available item after deletion.
- [x] Enter/double-click opens a real group regardless of member count; synthetic ungrouped entries continue previewing their model. F2 focuses the existing name field for one editable item. Leave other multi-selection activation unchanged.
- [x] Ensure Escape in nested controls closes that control first and does not unexpectedly clear unrelated selection.
- [x] Verify targeted tests and `pnpm run check`; record evidence and update status.

**Acceptance:** Repeated Shift clicks grow/shrink one range; keyboard-only users can select multiple models, invoke trash, clear selection, open a one-model group, and rename an item. Ctrl/Cmd+A in search still selects text. Tab traverses the collection as one composite control, not hundreds of items.

**Continue prompt:** “Verify the branch/worktree and execute step 4 of docs/ux-essentials-plan.md.”

## Step 4 — Make existing-group organization available without dragging

**Status:** Implemented and covered by focused tests.

**Files:** `edit/model.svelte`, `multi-model.svelte`, `view/right-click-models.svelte`; new `view/group-select.svelte` only if shared UI is required; reuse `src/lib/api/shared/group_api.ts` and existing Select/Popover components; model/group grid refresh callbacks from step 1.

- [x] Test agent covers single/multiple models, destination outside current selection, same-group no-op, read-only mode, and API failure with no optimistic corruption.
- [x] Add a searchable “Move to group…” control for one or many models, loading destinations through existing `getAllGroups`. Exclude synthetic negative-id groups and handle loading/error/empty results explicitly.
- [x] Reuse `addModelsToGroup(group, models)` for assignment and `removeModelsFromGroup(models)` for ungrouping. Show all real destinations, not only groups already represented in the selection.
- [x] Reconcile model membership and affected group lists after success so source cards/counts and the current group page stay accurate. Keep group assignment exclusive and labels unchanged.
- [x] Retain existing New group and Remove from group operations, with consistent text and disabled states. Use the same operation from the context menu and editor.
- [x] Verify targeted tests and `pnpm run check`; record evidence and update status.

**Acceptance:** A single ungrouped model can move into any existing group without selecting another member first. A failed move leaves original membership intact. Moving all members out of the current group produces a sensible empty/navigation state. Labels are preserved.

**Continue prompt:** “Verify the branch/worktree and execute step 5 of docs/ux-essentials-plan.md.”

## Step 5 — Repair dragging and add group destinations

**Status:** Implemented and covered by focused tests.

**Files:** `src/lib/drag-selected-models.svelte.ts`; `view/drag-selected-models.svelte`, `drag-selected-models-root.svelte`, `group-grid.svelte`, `group-page.svelte`; `src/lib/components/app-sidebar.svelte`; drag tests and sidebar tests.

- [x] Test agent writes source-to-root integration tests rather than only testing the five-pixel threshold: sidebar text and nested SVG/path targets, an in-grid group destination, selected batch, unselected source, unsupported destination, same group, Escape, blur, release outside app, read-only mode, and rejected mutation.
- [x] Give the root sole responsibility for resolving and completing a drop before clearing the snapshot. Resolve destinations with `Element.closest`, including SVG descendants. Avoid starting a drag on checkboxes, buttons, inputs, or blank collection space.
- [x] Keep the current custom internal drag model; do not switch the application to browser native file dragging and risk the existing Tauri OS import integration. Track movement/release at window level and clear state on cancellation/blur/unmount. Use pointer cancellation where pointer events are introduced; preserve ordinary touch scrolling and the non-drag control from step 4.
- [x] Add group drop targets to real group cards/rows and the active group's header. Ignore synthetic groups and no-op memberships. Use the existing group assignment API and reconcile the affected views after a drop.
- [x] Preserve sidebar label drops as additive labeling, avoiding duplicate labels. Highlight the actual valid destination and show “Add label” versus “Move to group” intent. Invalid targets show no success affordance.
- [x] Complete mutation and sidebar/collection refresh with explicit failure feedback. Cancelled drags never call an API, and mouseup cannot turn into an unintended card activation.
- [x] Verify targeted tests and `pnpm run check`; record evidence and update status.

**Acceptance:** Dragging one or several models onto a label's icon or text applies the label; dropping onto a group in the same grid moves membership exactly once. Source and target update immediately after success. Escape/window blur cancels cleanly. External OS file drops still import through Tauri.

**Continue prompt:** “Verify the branch/worktree and execute step 6 of docs/ux-essentials-plan.md.”

## Step 6 — Finish feedback, discoverability, and accessible controls

**Status:** Implemented and covered by focused tests.

**Files:** `view/model-grid.svelte`, `group-grid.svelte`, `search-input.svelte`, `right-click-models.svelte`, `selection-panel.svelte`; `edit/model.svelte`, `multi-model.svelte`, `group.svelte`; reuse `view/empty-state.svelte` and `spinner.svelte`.

- [x] Test agent covers empty library versus zero search results, clear-search/reset filters, initial loading, page-load failure/retry, accessible names, and absent platform capabilities.
- [x] Render distinct results states: loading, empty library with Import navigation, no matching results with clear-filter action, and failed load with Retry. Preserve existing rows during pagination failure.
- [x] Add a visible selection count and concise shortcut hints for the newly supported actions. Give search an accessible label and a clear button that immediately resets its debounce/filter.
- [x] Add accessible names/tooltips to changed icon actions and selection checkboxes. Hide or disable unsupported Open in folder/slicer actions based on the injected APIs, matching the editor behavior.
- [ ] Keep the existing visual system and mobile preview/back behavior. Confirm the action row wraps or remains usable at desktop narrow widths rather than introducing a redesign. (Visual inspection unavailable.)
- [x] Verify targeted tests and `pnpm run check`; record evidence and update status.

**Acceptance:** Users can distinguish an empty library, zero matches, loading, and failure, and can act to recover. Every changed icon control has a usable accessible name. Browser/share views do not offer actions that silently do nothing.

**Continue prompt:** “Verify the branch/worktree and execute step 7 of docs/ux-essentials-plan.md.”

## Step 7 — Verify the complete workflows and consolidate documentation

**Status:** Automated verification complete; visual and native verification unavailable.

- [x] Run all required frontend checks: `pnpm run check`, `pnpm run lint`, `pnpm run format:check`, `pnpm run test`.
- [x] Run the Svelte MCP autofixer on changed `.svelte`/`.svelte.ts` files if available, fix reported issues, and rerun it. If unavailable, record that explicitly.
- [ ] For each new behavioral guard, temporarily break its guarded line, demonstrate an assertion failure rather than a compile error, then restore and rerun the targeted test. Record this in the step evidence; do not retain broken code.
- [ ] Start the demo UI with `VITE_API_PLATFORM=demo pnpm run dev:web -- --host 127.0.0.1`. Exercise model grid, group grid, split view, group detail, label view, favorites, import results, and Trash. Verify keyboard focus/input safety and error recovery with mocked APIs. Demo evidence is not native Tauri evidence.
- [ ] Run a native desktop smoke test for OS file import plus internal drag, if a runnable desktop is available. Record any unavailable platform rather than claiming it passed.
- [ ] Verify at typical desktop and narrow widths, once in a batched inspection and once after fixes if needed. Avoid unrelated aesthetic changes.
- [x] Search changed names/behavior through comments, docs, and test descriptions. Add concise user-facing selection/organization guidance to the appropriate existing documentation, or turn this plan into a reference if none exists.
- [x] Obtain independent change review and fix valid findings. Keep human review required before merge; no push/merge is authorized.
- [x] Record final commands, results, skipped native/platform checks, and remaining product questions. Remove temporary files.

**Evidence:** `pnpm run check`, `pnpm run lint`, `pnpm run format:check`, and `pnpm run test` passed; the latest full frontend run covered 475 tests. `pnpm run build` passed with a chunk-size warning. `cargo fmt --all`, workspace Clippy, `cargo test -p db -p service` and the focused web share privacy test passed; one service helper test is intentionally ignored. The first sandboxed service run could not bind Wiremock ports; the permitted loopback rerun passed. The Svelte MCP was unavailable. Aikido could not authenticate without its API key or an accessible keychain. No browser was connected, so demo, narrow-width, screen-reader and native Tauri smoke tests were not run. Numerous new behavioral tests were observed failing before fixes or under restored mutations; a per-guard mutation audit remains incomplete.

The scoped Rust amendment below was implemented with a dedicated test agent and the required Rust checks.

### Amendment: include empty groups

Review found that the database and demo group listings derive groups from models, so empty groups cannot appear as destinations. Add owned empty groups to the existing listing with filter, sort, pagination, and resource semantics preserved; update demo parity and ensure empty group cards and details render safely. Dedicated agents cover the database and demo regressions. Verify Rust formatting, clippy and relevant tests in addition to the frontend checks. Outside-window drag release remains subject to native desktop verification.

Sync cannot distinguish a legacy empty group that was never visible from an intentionally deleted empty group without durable deletion records. Preserve unmatched empty groups instead of deleting them; this means an empty group deleted on one device may reappear from another. Empty groups must contain a model before project assignment, matching the existing resource API.

## Verification commands by surface

Latest verification on 2026-11-17: frontend check, lint, format check and all 555 tests passed; the db, service and web test suites passed, including 301 web tests. `cargo fmt --all --check` and Clippy for db, service and web passed (with an existing web warning). Workspace-wide Clippy could not build the desktop target because the OCCT cache was absent and its source download could not resolve in the sandbox. Native and visual desktop smoke tests remain unverified. Production sync remains unavailable: the desktop client intentionally pauses sync. Ungrouped model cards in Groups now also support Delete and context-menu trash; real-group and mixed selections remain protected.

```bash
pnpm exec vitest run src/lib/components/view/grids.test.ts
pnpm exec vitest run src/lib/components/view/drag-selected-models.test.ts
pnpm exec vitest run src/lib/components/edit/model.test.ts
pnpm exec vitest run src/lib/components/app-sidebar.test.ts
pnpm exec vitest run src/routes/import/page.test.ts src/routes/trash/page.test.ts
pnpm run check
pnpm run lint
pnpm run format:check
pnpm run test
```

Add newly created focused test paths to the relevant step's recorded commands. Tests use the existing Vitest/jsdom and Testing Library patterns, stub APIs, and never delete real user models.

## Deferred or unverified

- Filesystem folder moves, nested group hierarchies, clipboard cut/copy/paste, permanent-delete shortcuts, custom hotkey configuration, drag reordering, and a global undo system are outside this elementary repair plan.
- Desktop WebKit, Windows/macOS key conventions, touch dragging, screen-reader output, and visual contrast were not exercised in this code audit. Browser and native checks above must report their actual coverage.
- No health score is assigned from source inspection alone; it would imply evidence the audit did not collect.
