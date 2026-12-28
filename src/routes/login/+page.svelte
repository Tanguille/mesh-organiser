<script lang="ts">
  import * as Card from "#lib/components/ui/card/index.js";
  import { Input } from "#lib/components/ui/input/index.js";
  import { Label } from "#lib/components/ui/label/index.js";
  import { getContainer } from "#lib/api/dependency_injection";
  import { IUserApi, IUserLoginApi } from "#lib/api/shared/user_api";
  import { toast } from "svelte-sonner";
  import { onMount } from "svelte";
  import { goto } from "$app/navigation";
  import { resolve } from "$app/paths";
  import { page } from "$app/state";
  import { Button } from "#lib/components/ui/button/index.js";
  import AsyncButton from "#lib/components/ui/button/async-button.svelte";

  // The codes the server's OIDC callback redirects here with.
  const oidcErrors = new Map([
    [
      "oidc_no_account",
      "Your verified email address matches no account that can be linked. Ask your administrator to check it.",
    ],
    [
      "oidc_denied",
      "Your identity provider account is not allowed to sign in here.",
    ],
    ["oidc_failed", "Sign-in failed. Please try again."],
  ]);

  let email = $state<string>("");
  let password = $state<string>("");
  let userApi = getContainer().optional<IUserApi>(IUserApi);
  let loginApi = getContainer().optional<IUserLoginApi>(IUserLoginApi);
  let hasOidc = $state(false);
  const oidcError = $derived(
    oidcErrors.get(page.url.searchParams.get("error") ?? ""),
  );

  async function login() {
    if (!loginApi) {
      return;
    }

    if (!email || !password) {
      toast.error("Please enter both an email and password.");
      return;
    }

    try {
      await loginApi.loginUser(email, password);
      location.href = resolve("/");
    } catch {
      toast.error("Login failed. Please check your credentials and try again.");
    }
  }

  function onEnterTryLogin(event: KeyboardEvent) {
    if (event.key === "Enter") {
      login();
    }
  }

  onMount(async () => {
    if (!userApi) {
      return;
    }

    if (await userApi.isAuthenticated()) {
      await goto(resolve("/"));
      return;
    }

    // Without an answer, the password form still works.
    hasOidc = (await loginApi?.isOidcEnabled().catch(() => false)) ?? false;
  });
</script>

<div class="flex h-full items-center justify-center">
  <Card.Root class="w-[400px]">
    <Card.Header>
      <Card.Title>Login</Card.Title>
      <Card.Description>
        Ask your administrator to create an account for you if you do not have
        one.
      </Card.Description>
    </Card.Header>
    <Card.Content class="grid gap-5">
      {#if oidcError}
        <p role="alert" class="text-sm text-destructive">{oidcError}</p>
      {/if}
      <div class="grid gap-3">
        <Label for="email">Email</Label>
        <Input
          id="email"
          type="email"
          onkeydown={onEnterTryLogin}
          bind:value={email}
          autocomplete="on"
          aria-autocomplete="list"
        />
      </div>
      <div class="grid gap-3">
        <Label for="password">Password</Label>
        <Input
          id="password"
          type="password"
          onkeydown={onEnterTryLogin}
          bind:value={password}
          autocomplete="on"
          aria-autocomplete="list"
        />
      </div>
    </Card.Content>
    <Card.Footer class="justify-end gap-2">
      {#if hasOidc}
        <!-- Served by the server, so the browser has to leave the app for it. -->
        <Button
          href="/api/v1/login/oidc"
          variant="outline"
          data-sveltekit-reload
        >
          Sign in with SSO
        </Button>
      {/if}
      <AsyncButton onclick={login}>Login</AsyncButton>
    </Card.Footer>
  </Card.Root>
</div>
