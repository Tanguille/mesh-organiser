<script lang="ts">
  import { getContainer } from "#lib/api/dependency_injection";
  import type { Model } from "#lib/api/shared/model_api";
  import { ISidebarStateApi } from "#lib/api/shared/sidebar_state_api";
  import { ISlicerApi, type SlicerEntry } from "#lib/api/shared/slicer_api";
  import { AsyncButton, Button } from "../ui/button";
  import Slice from "@lucide/svelte/icons/slice";
  import * as DropdownMenu from "#lib/components/ui/dropdown-menu/index.js";
  import { onMount } from "svelte";
  import { configuration } from "#lib/configuration.svelte";
  import type { ClassValue } from "svelte/elements";

  const componentProps: {
    models: Model | Model[];
    class?: ClassValue;
    onOpen?: () => void;
  } = $props();
  const slicerApi = getContainer().optional<ISlicerApi>(ISlicerApi);
  const sidebarApi =
    getContainer().optional<ISidebarStateApi>(ISidebarStateApi);
  let slicers = $state<SlicerEntry[]>([]);

  async function onOpenInSpecificSlicer(slicerEntry: SlicerEntry) {
    if (!slicerEntry.installed) {
      return;
    }

    configuration.slicer = slicerEntry.slicer;
    await onOpenInSlicer();
  }

  async function onOpenInSlicer() {
    if (!slicerApi) return;
    let models = componentProps.models;
    if (!Array.isArray(models)) {
      models = [models];
    }

    await slicerApi.openInSlicer(models);
    componentProps.onOpen?.();
  }

  onMount(async () => {
    if (sidebarApi || !slicerApi) {
      return;
    }
    slicers = await slicerApi.availableSlicers();
  });
</script>

{#if slicerApi && sidebarApi}
  <AsyncButton
    class={componentProps.class?.toString() ?? ""}
    onclick={onOpenInSlicer}
  >
    <Slice /> Open in slicer
  </AsyncButton>
{:else if slicerApi}
  <DropdownMenu.Root>
    <DropdownMenu.Trigger>
      {#snippet child({ props: triggerProps })}
        <Button {...triggerProps} class={componentProps.class}>
          <Slice /> Open in slicer
        </Button>
      {/snippet}
    </DropdownMenu.Trigger>
    <DropdownMenu.Content align="start">
      {#each slicers as slicer (slicer.slicer)}
        <DropdownMenu.Item onclick={() => onOpenInSpecificSlicer(slicer)}>
          Open in {slicer.slicer}
        </DropdownMenu.Item>
      {/each}
    </DropdownMenu.Content>
  </DropdownMenu.Root>
{/if}
