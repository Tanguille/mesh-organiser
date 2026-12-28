<script lang="ts">
  import { onMount } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import { toast } from "svelte-sonner";
  import TriangleAlert from "@lucide/svelte/icons/triangle-alert";
  import Search from "@lucide/svelte/icons/search";
  import X from "@lucide/svelte/icons/x";
  import { getContainer } from "#lib/api/dependency_injection";
  import { IInternalBrowserApi } from "#lib/api/shared/internal_browser_api";
  import type {
    IModelSearchApi,
    ModelSearchResult,
    ModelSiteInfo,
  } from "#lib/api/shared/model_search_api";
  import { Badge } from "#lib/components/ui/badge/index.js";
  import { AsyncButton, Button } from "#lib/components/ui/button/index.js";
  import { Card } from "#lib/components/ui/card";
  import { CheckboxWithLabel } from "#lib/components/ui/checkbox/index";
  import { Input } from "#lib/components/ui/input/index.js";
  import EmptyState from "#lib/components/view/empty-state.svelte";
  import Spinner from "#lib/components/view/spinner.svelte";
  import {
    clearSearch,
    enabledSites,
    loadMore,
    loadSites,
    modelSearch,
    refreshLinkedPages,
    runSearch,
    searchErrorMessage,
    toggleSite,
    visibleResults,
  } from "#lib/model_search.svelte";

  const { api }: { api: IModelSearchApi } = $props();

  const internalBrowserApi =
    getContainer().optional<IInternalBrowserApi>(IInternalBrowserApi);

  // Card keys (site:id) whose thumbnail failed to load.
  const brokenThumbnails = new SvelteSet<string>();

  const cards = $derived(visibleResults());
  const enabled = $derived(enabledSites());
  const linkedPages = $derived(new Set(modelSearch.linkedPages));
  const siteNames = $derived(
    new Map(modelSearch.sites.map((site) => [site.site, site.name])),
  );
  const anyHasMore = $derived(
    enabled.some((site) => modelSearch.statusBySite[site.site]?.hasMore),
  );
  const allSettled = $derived(
    enabled.every((site) => {
      const state = modelSearch.statusBySite[site.site]?.state;

      return state === "done" || state === "failed";
    }),
  );
  const failedSites = $derived(
    enabled.filter(
      (site) => modelSearch.statusBySite[site.site]?.state === "failed",
    ),
  );

  onMount(() => {
    void loadSites(api);
    // The search view is remounted after an import, with its results kept.
    void refreshLinkedPages(api);
  });

  function chipLabel(site: ModelSiteInfo): string {
    const state = modelSearch.statusBySite[site.site]?.state;
    if (state === "done") {
      return `${site.name} · ${modelSearch.resultsBySite[site.site]?.length ?? 0}`;
    }

    return state === "failed" ? `${site.name} · failed` : site.name;
  }

  function cardKey(result: ModelSearchResult): string {
    return `${result.site}:${result.id}`;
  }

  // The built-in browser, never the external one even when
  // `open_links_in_external_browser` is set: on desktop only the built-in
  // browser redirects a model's download into the app. Only https pages open,
  // so a `javascript:` URL from a site's API can never run in the app.
  async function openPage(url: string): Promise<void> {
    if (internalBrowserApi && url.startsWith("https://")) {
      await internalBrowserApi.openInternalBrowser(url);
    }
  }

  async function importResult(result: ModelSearchResult): Promise<void> {
    const promise = api.importResult(result);
    toast.promise(promise, {
      loading: `Downloading ${result.title}`,
      success: `Downloaded ${result.title}`,
      error: searchErrorMessage,
    });
    // The toast shows the failure; rethrowing would add a second one.
    await promise.catch(() => {});
  }

  function onSubmit(event: SubmitEvent) {
    event.preventDefault();
    void runSearch(api);
  }
</script>

<div class="flex min-h-0 grow flex-col gap-3">
  <form class="flex flex-row gap-2" onsubmit={onSubmit}>
    <Input
      bind:value={modelSearch.text}
      aria-label="Search model sites"
      placeholder="Search model sites"
      class="grow"
    />
    <Button type="submit"><Search /> Search</Button>
    {#if modelSearch.submittedText}
      <Button variant="outline" onclick={clearSearch}><X /> Clear</Button>
    {/if}
  </form>

  <div class="flex flex-row flex-wrap items-center gap-2">
    {#each modelSearch.sites as site (site.site)}
      {const status = $derived(modelSearch.statusBySite[site.site])}
      {#if !site.usable}
        <Button
          size="sm"
          variant="outline"
          aria-pressed={false}
          disabled
          title="Add the key under Settings → Model sites"
        >
          {site.name} · needs API key
        </Button>
      {:else}
        <Button
          size="sm"
          variant={enabled.includes(site) ? "default" : "outline"}
          aria-pressed={enabled.includes(site)}
          title={status?.state === "failed" ? status.error : undefined}
          onclick={() => toggleSite(api, site.site)}
        >
          {#if status?.state === "loading"}
            <Spinner />
          {:else if status?.state === "failed"}
            <TriangleAlert />
          {/if}
          {chipLabel(site)}
        </Button>
      {/if}
    {/each}
    <CheckboxWithLabel label="Free only" bind:value={modelSearch.freeOnly} />
  </div>

  {#if modelSearch.submittedText}
    <div class="flex min-h-0 grow flex-col gap-3 overflow-y-auto">
      {#if cards.length > 0}
        <div class="grid grid-cols-[repeat(auto-fill,minmax(14rem,1fr))] gap-3">
          {#each cards as card (cardKey(card.primary))}
            {const primary = $derived(card.primary)}
            <Card class="flex flex-col gap-2 overflow-hidden p-2">
              {#if
                primary.thumbnail_url && !brokenThumbnails.has(cardKey(primary))
              }
                <img
                  src={primary.thumbnail_url}
                  alt=""
                  loading="lazy"
                  referrerpolicy="no-referrer"
                  class="aspect-square w-full rounded-md bg-muted object-cover"
                  onerror={() => brokenThumbnails.add(cardKey(primary))}
                />
              {:else}
                <div class="aspect-square w-full rounded-md bg-muted"></div>
              {/if}
              <div class="line-clamp-2 font-medium" title={primary.title}>
                {primary.title}
              </div>
              {#if primary.author}
                <div class="text-sm text-muted-foreground">
                  {primary.author}
                </div>
              {/if}
              <div class="flex flex-row flex-wrap gap-1">
                {#if primary.license}
                  <Badge variant="outline">{primary.license}</Badge>
                {/if}
                {#if !primary.free}
                  <Badge>Paid</Badge>
                {/if}
                {#if
                  card.sources.some((source) =>
                    linkedPages.has(source.page_url),
                  )
                }
                  <Badge>In library</Badge>
                {/if}
              </div>
              <div class="flex flex-row flex-wrap gap-1">
                {#each card.sources as source (source.site)}
                  {const name = $derived(
                    siteNames.get(source.site) ?? source.site,
                  )}
                  {#if internalBrowserApi}
                    <Button
                      size="mi"
                      variant="outline"
                      onclick={() => openPage(source.page_url)}
                    >
                      {name}
                    </Button>
                  {:else}
                    <Badge variant="outline">{name}</Badge>
                  {/if}
                {/each}
              </div>
              <div class="mt-auto">
                {#if primary.direct_import}
                  <AsyncButton
                    class="w-full"
                    onclick={() => importResult(primary)}
                  >
                    Import
                  </AsyncButton>
                {:else if internalBrowserApi}
                  <AsyncButton
                    class="w-full"
                    onclick={() => openPage(primary.page_url)}
                  >
                    Open page
                  </AsyncButton>
                {/if}
              </div>
            </Card>
          {/each}
        </div>
      {:else if allSettled}
        <div class="h-40">
          <EmptyState>
            {enabled.length > 0 ? "No results" : "No sites enabled"}
          </EmptyState>
        </div>
      {/if}

      {#if failedSites.length > 0}
        <p class="text-sm text-muted-foreground">
          Search failed on
          {failedSites
            .map(
              (site) =>
                `${site.name}: ${
                  modelSearch.statusBySite[site.site]?.error ?? "unknown error"
                }`,
            )
            .join(" ")}
        </p>
      {/if}

      {#if anyHasMore}
        <AsyncButton class="mx-auto" onclick={() => loadMore(api)}>
          Load more
        </AsyncButton>
      {/if}
    </div>
  {/if}
</div>
