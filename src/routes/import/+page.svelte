<script lang="ts">
  import { Button, AsyncButton } from "#lib/components/ui/button/index.js";
  import { onDestroy, onMount, untrack } from "svelte";
  import {
    Card,
    CardHeader,
    CardTitle,
    CardContent,
    CardDescription,
  } from "#lib/components/ui/card";
  import GroupPage from "#lib/components/view/group-page.svelte";
  import ModelGrid from "#lib/components/view/model-grid.svelte";

  import File from "@lucide/svelte/icons/file";
  import Folder from "@lucide/svelte/icons/folder";
  import Undo2 from "@lucide/svelte/icons/undo-2";
  import { CheckboxWithLabel } from "#lib/components/ui/checkbox/index";
  import { countWriter } from "#lib/utils";
  import Flame from "@lucide/svelte/icons/flame";
  import {
    globalImportSettings,
    importState,
    resetImportState,
  } from "#lib/import.svelte";
  import {
    getGroupsOfModels,
    type Group,
    GroupOrderBy,
    IGroupApi,
  } from "#lib/api/shared/group_api";
  import {
    ImportStatus,
    ITauriImportApi,
  } from "#lib/api/shared/tauri_import_api";
  import { getContainer } from "#lib/api/dependency_injection";
  import { configuration } from "#lib/configuration.svelte";
  import { IInternalBrowserApi } from "#lib/api/shared/internal_browser_api";
  import { PredefinedModelStreamManager } from "#lib/api/shared/model_api";
  import Spinner from "#lib/components/view/spinner.svelte";
  import { IWebImportApi } from "#lib/api/shared/web_import_api";
  import { IHostApi, isCurrentPlatformDesktop } from "#lib/api/shared/host_api";
  import { IModelSearchApi } from "#lib/api/shared/model_search_api";
  import ModelSiteSearch from "#lib/components/view/model-site-search.svelte";
  import { modelSearch } from "#lib/model_search.svelte";

  const groupApi = getContainer().require<IGroupApi>(IGroupApi);
  const tauriImportApi =
    getContainer().optional<ITauriImportApi>(ITauriImportApi);
  const webImportApi = getContainer().optional<IWebImportApi>(IWebImportApi);
  const internalBrowserApi =
    getContainer().optional<IInternalBrowserApi>(IInternalBrowserApi);
  const hostApi = getContainer().optional<IHostApi>(IHostApi);
  const modelSearchApi =
    getContainer().optional<IModelSearchApi>(IModelSearchApi);
  let isDesktop = $state(false);

  let importedGroups = $state<Group[]>([]);
  let importedModels = $derived(importedGroups.map((g) => g.models).flat());
  let dialog_open = $state(false);

  const model_sites = [
    {
      name: "Thingiverse",
      url: "https://www.thingiverse.com/",
      icon: null,
      class: "",
    },
    {
      name: "MyMiniFactory",
      url: 'https://www.myminifactory.com/search#/?{"designType":"free-only"}',
      icon: null,
      class: "",
    },
    {
      name: "Printables",
      url: "https://www.printables.com/",
      icon: Flame,
      class: "col-span-2",
    },
    {
      name: "Makerworld",
      url: "https://www.makerworld.com/",
      icon: null,
      class: "",
    },
    {
      name: "Nexprint",
      url: "https://nexprint.com/",
      icon: null,
      class: "",
    },
  ];

  // Disables the import buttons while the native picker is open.
  async function withDialog(open: () => Promise<void> | undefined) {
    dialog_open = true;
    try {
      await open();
    } finally {
      dialog_open = false;
    }
  }

  async function handleWebImport() {
    await webImportApi?.openFilesForImporting();
  }

  function setDefaultImportSettings() {
    globalImportSettings.recursive =
      configuration.default_enabled_recursive_import;
    globalImportSettings.delete_after_import =
      configuration.default_enabled_delete_after_import;
  }

  onMount(setDefaultImportSettings);
  onDestroy(setDefaultImportSettings);

  onMount(async () => {
    if (hostApi) {
      isDesktop = await isCurrentPlatformDesktop(hostApi);
    }
  });

  let importGroupsLoadGen = 0;
  let importGroupsStatus = $state<"loading" | "failed" | "done">("done");

  $effect(() => {
    const status = importState.status;
    if (status != ImportStatus.Finished) {
      importedGroups = [];
      importGroupsLoadGen++; // cancel any in-flight group load
      return;
    }

    const importedModelIds = importState.imported_models
      .map((res) => res.model_ids)
      .flat();

    const generation = ++importGroupsLoadGen;
    importGroupsStatus = "loading";

    untrack(async () => {
      const groups = await getGroupsOfModels(
        groupApi,
        importedModelIds,
        GroupOrderBy.NameDesc,
      ).catch((e) => {
        console.error("Failed to load the imported models", e);
        return null;
      });
      if (generation !== importGroupsLoadGen) {
        return;
      }
      if (groups) {
        importedGroups = groups;
      }
      importGroupsStatus = groups ? "done" : "failed";
    });
  });
</script>

<div class="flex h-full justify-center">
  {#if importState.status == ImportStatus.Finished}
    <div class="flex w-full flex-col gap-1">
      <div class="mt-4 flex flex-row justify-center gap-5">
        <Button onclick={resetImportState}>
          <Undo2 /> Import another model
        </Button>
        <div class="my-auto">
          Imported
          {countWriter(
            "group",
            importedGroups.filter((g) => g.meta.id >= 0),
          )}, {countWriter("model", importedModels)}
        </div>
      </div>
      {#if importedGroups.length === 1 && importedGroups[0].meta.id >= 0}
        <div class="overflow-hidden">
          <GroupPage
            initialEditMode={true}
            group={importedGroups[0].meta}
            onGroupDelete={() => (importedGroups[0].meta.id = -1)}
            onAllModelsDelete={resetImportState}
          />
        </div>
      {:else if importedModels.length > 0}
        <div class="w-full grow overflow-hidden">
          <ModelGrid
            modelStream={new PredefinedModelStreamManager(importedModels)}
            default_show_multiselect_all={true}
            initialEditMode={true}
            onEmpty={resetImportState}
          />
        </div>
      {:else if importGroupsStatus === "loading"}
        <div class="flex h-full w-full items-center justify-center">
          <Spinner />
        </div>
      {:else}
        <div class="flex h-full w-full items-center justify-center text-sm">
          {#if importGroupsStatus === "failed"}
            Could not load the imported models.
          {:else}
            No models were imported.
          {/if}
        </div>
      {/if}
    </div>
  {:else if importState.status == ImportStatus.Idle}
    <!-- An active search takes the whole page, so its results can scroll. -->
    <div
      class={
        modelSearch.submittedText
          ? "flex h-full w-full flex-col gap-4 overflow-hidden p-4"
          : "my-auto flex h-fit flex-col gap-5"
      }
    >
      {#if modelSearchApi}
        <ModelSiteSearch api={modelSearchApi} />
      {/if}
      <!-- The import cards come back once the search is cleared. -->
      {#if !modelSearch.submittedText}
        {#if tauriImportApi}
          <Card>
            <CardHeader>
              <CardTitle>Import</CardTitle>
              <CardDescription>Import 3d models via files</CardDescription>
            </CardHeader>
            <CardContent class="flex flex-col gap-4">
              <div class="grid grid-cols-2 gap-4">
                <Button
                  class="grow"
                  onclick={() =>
                    withDialog(() => tauriImportApi?.openFilesForImporting())
                  }
                  disabled={dialog_open}
                >
                  <File /> Import File
                </Button>
                <Button
                  class="grow"
                  onclick={() =>
                    withDialog(() => tauriImportApi?.openFolderForImporting())
                  }
                  disabled={dialog_open}
                >
                  <Folder /> Import Folder
                </Button>
              </div>

              <div
                class="flex h-[150px] w-full items-center justify-center rounded-md border border-dashed text-sm"
              >
                <p>Drag and drop files here</p>
              </div>

              <CheckboxWithLabel
                label="Import folder recursively"
                bind:value={globalImportSettings.recursive}
              />
              <CheckboxWithLabel
                label="Delete files after import"
                bind:value={globalImportSettings.delete_after_import}
                disabled={globalImportSettings.import_as_path}
              />
            </CardContent>
          </Card>
        {/if}

        {#if webImportApi}
          <Card>
            <CardHeader>
              <CardTitle>Import</CardTitle>
              <CardDescription>Import 3d models via upload</CardDescription>
            </CardHeader>
            <CardContent class="flex flex-col gap-4">
              <Button
                class="grow"
                onclick={handleWebImport}
                disabled={dialog_open}
              >
                <File /> Import Files
              </Button>
            </CardContent>
          </Card>
        {/if}

        {#if internalBrowserApi}
          <Card>
            <CardHeader>
              <CardTitle>Open model website</CardTitle>
              <CardDescription>
                Browse external repositories in a new window.{#if isDesktop}
                  <br />Downloads are redirected to this application.
                {/if}
              </CardDescription>
            </CardHeader>
            <CardContent class="grid grid-cols-2 gap-4">
              {#each model_sites as site (site.url)}
                <AsyncButton
                  onclick={() =>
                    internalBrowserApi?.openInternalBrowser(site.url) ??
                    Promise.resolve()
                  }
                  class={site.class}
                >
                  {#if site.icon}
                    <site.icon />
                  {/if}
                  {site.name}
                </AsyncButton>
              {/each}
            </CardContent>
          </Card>
        {/if}
      {/if}
    </div>
  {:else if importState.status == ImportStatus.Failure}
    <div class="my-auto flex flex-col items-center gap-4">
      <h1>Import failed</h1>
      <p class="text-sm">
        An error occurred during the import process. Please try again.
      </p>
      <p class="text-sm">{importState.failure_reason}</p>
      <Button onclick={resetImportState} class="mt-4"><Undo2 /> Go back</Button>
    </div>
  {:else}
    <div class="my-auto flex flex-col items-center gap-2">
      {#if importState.current_importing_group}
        <h1>Group: {importState.current_importing_group}</h1>
      {/if}
      {#if importState.status == ImportStatus.ProcessingThumbnails}
        <h1>
          Generated {importState.finished_thumbnails_count}/{
            importState.model_count
          }
          thumbnails...
        </h1>
      {:else if importState.imported_models_count > 0}
        <h1>
          Imported {importState.imported_models_count}/{importState.model_count}
          models...
        </h1>
      {:else}
        <h1>Importing model...</h1>
      {/if}
      <Spinner />
    </div>
  {/if}
</div>
