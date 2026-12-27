<script lang="ts">
  import {
    Card,
    CardHeader,
    CardTitle,
    CardContent,
  } from "#lib/components/ui/card";

  import { Label } from "#lib/components/ui/label";
  import { Input } from "#lib/components/ui/input";

  import { debounce } from "#lib/utils";
  import type { ClassValue } from "svelte/elements";
  import CardActionMenu from "./card-action-menu.svelte";
  import Ungroup from "@lucide/svelte/icons/ungroup";
  import LinkButton from "#lib/components/view/link-button.svelte";
  import Button from "../ui/button/button.svelte";
  import ResourceSelect from "#lib/components/view/resource-select.svelte";
  import NotebookText from "@lucide/svelte/icons/notebook-text";
  import NotebookPen from "@lucide/svelte/icons/notebook-pen";
  import Edit from "@lucide/svelte/icons/edit";
  import { type Group, IGroupApi } from "#lib/api/shared/group_api";
  import {
    IResourceApi,
    type ResourceMeta,
  } from "#lib/api/shared/resource_api";
  import { getContainer } from "#lib/api/dependency_injection";
  import { updateSidebarState } from "#lib/sidebar_data.svelte";
  import { IModelApi } from "#lib/api/shared/model_api";
  import { IResourceFolderApi } from "#lib/api/shared/resource_folder_api";
  import { onMount, tick } from "svelte";
  import { configurationMeta } from "#lib/configuration.svelte";

  const props: {
    group: Group;
    class?: ClassValue;
    settingsVertical?: boolean;
    onDelete?: (group: Group) => void;
    renameRequested?: number;
  } = $props();
  const tracked_group = $derived(props.group);
  const initialEditMode = $derived(!(props.settingsVertical ?? false));
  let deletedId = $state<number | null>(null);
  let editMode = $derived(initialEditMode);
  let nameInput = $state<HTMLInputElement | null>(null);

  $effect(() => {
    const request = props.renameRequested;
    if (!request || configurationMeta.applicationReadOnly) return;
    editMode = true;
    tick().then(() => {
      if (props.renameRequested !== request) return;
      nameInput?.focus();
      nameInput?.select();
    });
  });

  const links = $derived([
    ...new Set(tracked_group.models.map((x) => x.link).filter((x) => x)),
  ]);

  let link = $derived(links.length === 1 ? links[0]! : null);
  let link_disabled = $derived(links.length > 1);
  let resource = $derived(tracked_group.resource);
  let availableResources = $state<ResourceMeta[]>([]);
  const groupApi = getContainer().require<IGroupApi>(IGroupApi);
  const modelApi = getContainer().require<IModelApi>(IModelApi);
  const resourceApi = getContainer().require<IResourceApi>(IResourceApi);
  const resourceFolderApi =
    getContainer().optional<IResourceFolderApi>(IResourceFolderApi);

  async function onUngroup() {
    const affected = $state.snapshot(tracked_group);
    await groupApi.deleteGroup(affected.meta);
    props.onDelete?.(affected);
    deletedId = affected.meta.id;
    await updateSidebarState();
  }

  const save_group_debounced = debounce(async (edited_group: Group) => {
    await groupApi.editGroup(edited_group.meta);
  }, 1000);

  function onUpdateGroup() {
    let snapshot = $state.snapshot(tracked_group);
    save_group_debounced(snapshot);
  }

  async function onUpdateResource() {
    await resourceApi.setResourceOnGroup(resource, tracked_group.meta.id);
  }

  const save_link_on_models_debounced = debounce(
    async (group: Group, link: string | null) => {
      for (const model of group.models) {
        model.link = link;
      }

      // Edit all models concurrently rather than awaiting one round-trip per model.
      await Promise.all(group.models.map((model) => modelApi.editModel(model)));
    },
    1000,
  );

  function onUpdateModels() {
    const snapshot = $state.snapshot(tracked_group);
    const link_snapshot = $state.snapshot(link);
    save_link_on_models_debounced(snapshot, link_snapshot);
  }

  async function onNewResource() {
    let newResource = await resourceApi.addResource(tracked_group.meta.name);
    tracked_group.resource = newResource;
    await resourceApi.setResourceOnGroup(newResource, tracked_group.meta.id);
    await updateSidebarState();
    availableResources.push(newResource);
  }

  async function openResourceInFolder() {
    if (resource && resourceFolderApi) {
      await resourceFolderApi.openResourceFolder(resource);
    }
  }

  onMount(async () => {
    availableResources = await resourceApi.getResources();
  });
</script>

{#if deletedId !== tracked_group.meta.id}
  <Card class={props.class}>
    <CardHeader class="relative">
      <div
        class="{props.settingsVertical
          ? 'mr-10 grid grid-cols-1'
          : 'flex flex-row'} gap-2"
      >
        <CardTitle>Group '{tracked_group.meta.name}'</CardTitle>
        <p class="my-auto ml-2 text-xs font-thin">
          Created {tracked_group.meta.created.toLocaleDateString()}
        </p>
        {#if !!resource}
          <p class="my-auto ml-2 text-xs font-thin">
            Part of project '{resource.name}'
          </p>
        {/if}
      </div>

      <div class="absolute top-5 right-0 mr-8">
        {#if editMode && !configurationMeta.applicationReadOnly}
          <CardActionMenu
            label="Ungroup models"
            icon={Ungroup}
            onclick={onUngroup}
          />
        {:else if !configurationMeta.applicationReadOnly}
          <Button
            size="sm"
            class="w-9"
            variant="ghost"
            aria-label="Edit group"
            onclick={() => (editMode = true)}
          >
            <Edit />
          </Button>
        {/if}
      </div>
    </CardHeader>
    <CardContent class="text-sm">
      {#if editMode && !configurationMeta.applicationReadOnly}
        {@render EditContent()}
      {:else}
        {@render ViewContent()}
      {/if}
    </CardContent>
  </Card>
{/if}

{#snippet ViewContent()}
  <div class="flex flex-row gap-4">
    <LinkButton
      class="grow"
      {link}
      visible={!(link_disabled || link === null)}
      withFallback={true}
    />
    {#if resourceFolderApi}
      <Button class="grow" disabled={!resource} onclick={openResourceInFolder}>
        <NotebookText /> Open project
      </Button>
    {/if}
  </div>
{/snippet}

{#snippet EditContent()}
  <div
    class={
      props.settingsVertical
        ? "grid w-full items-center gap-4"
        : "grid grid-cols-3 gap-4"
    }
  >
    <div class="flex flex-col space-y-1.5">
      <Label for="name">Name</Label>
      <Input
        id="name"
        bind:ref={nameInput}
        placeholder="Name of the model"
        oninput={onUpdateGroup}
        bind:value={tracked_group.meta.name}
      />
    </div>
    <div class="flex flex-col space-y-1.5">
      <Label for="link">Link/Url</Label>
      <div class="flex flex-row gap-2">
        {#if link_disabled}
          <Input
            placeholder="Multiple Links"
            oninput={onUpdateModels}
            disabled={true}
          />
        {:else}
          <Input
            id="link"
            placeholder="Where did this model come from?"
            oninput={onUpdateModels}
            bind:value={() => link, (val) => (link = val)}
          />

          <LinkButton {link} />
        {/if}
      </div>
    </div>
    {#if tracked_group.models.length > 0}
      <div class="flex flex-col space-y-1.5">
        <Label>Project</Label>
        <div class="flex flex-row gap-2">
          <ResourceSelect
            clazz="truncate grow"
            onchange={onUpdateResource}
            {availableResources}
            bind:value={
              () =>
                availableResources.find((r) => r.id === resource?.id) || null,
              (val) => (tracked_group.resource = val)
            }
          />
          {#if resource}
            <Button class="h-full" onclick={openResourceInFolder}>
              <NotebookText /> Open project
            </Button>
          {:else if resourceFolderApi}
            <Button class="h-full" onclick={onNewResource}>
              <NotebookPen /> Create project
            </Button>
          {/if}
        </div>
      </div>
    {/if}
  </div>
{/snippet}
