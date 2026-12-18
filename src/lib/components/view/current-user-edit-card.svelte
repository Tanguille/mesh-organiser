<script lang="ts">
  import { getContainer } from "#lib/api/dependency_injection";
  import {
    IAdminUserApi,
    ISwitchUserApi,
    IUserApi,
    IUserLoginApi,
    IUserManageSelfApi,
    IUserTokenApi,
    type User,
  } from "#lib/api/shared/user_api";
  import {
    Card,
    CardContent,
    CardHeader,
    CardTitle,
  } from "#lib/components/ui/card";
  import { onMount } from "svelte";
  import Button from "#lib/components/ui/button/button.svelte";
  import { Separator } from "#lib/components/ui/separator/index.js";
  import { Input } from "#lib/components/ui/input/index.js";
  import { Label } from "#lib/components/ui/label/index.js";
  import { IHostApi, isCurrentPlatformDesktop } from "#lib/api/shared/host_api";
  import { toast } from "svelte-sonner";
  import { currentUser } from "#lib/configuration.svelte";
  import {
    IDiskUsageInfoApi,
    type DiskUsageInfo,
  } from "#lib/api/shared/disk_usage_info_api";
  import { debounce, toReadableSize } from "#lib/utils";
  import AsyncButton from "../ui/button/async-button.svelte";
  import { IUserSyncApi } from "#lib/api/shared/user_sync_api";

  const loginApi = getContainer().optional<IUserLoginApi>(IUserLoginApi);
  const hostApi = getContainer().optional<IHostApi>(IHostApi);
  const currentUserEditApi =
    getContainer().optional<IUserManageSelfApi>(IUserManageSelfApi);
  const diskUsageInfoApi =
    getContainer().optional<IDiskUsageInfoApi>(IDiskUsageInfoApi);
  const userTokenApi = getContainer().optional<IUserTokenApi>(IUserTokenApi);
  const userSyncApi = getContainer().optional<IUserSyncApi>(IUserSyncApi);
  const userAdminApi = getContainer().optional<IAdminUserApi>(IAdminUserApi);
  const userSwitchApi = getContainer().optional<ISwitchUserApi>(ISwitchUserApi);
  const userApi = getContainer().optional<IUserApi>(IUserApi);

  let diskUsage = $state<DiskUsageInfo | null>(null);
  let password = $state<string>("");
  let password2 = $state<string>("");
  let isDesktop = $state<boolean>(false);
  // The account the edits go to; null until it loads.
  let editedUser = $state<User | null>(null);

  const saveUserDebounced = debounce(async (editedUser: User) => {
    if (!currentUserEditApi) {
      return;
    }

    if (editedUser.username.length <= 0) {
      toast.error("Username cannot be empty");
      return;
    }

    if (editedUser.email.length <= 0 || !editedUser.email.includes("@")) {
      toast.error("Email is not valid");
      return;
    }

    try {
      await currentUserEditApi.editSelf(editedUser);
      // The sidebar reads the global user, so mirror the edit when it is that same account.
      // An online account is a separate server user, even if its id matches the local one.
      if (
        editedUser.id === currentUser.id &&
        !currentUser.permissions.onlineAccount
      ) {
        currentUser.username = editedUser.username;
        currentUser.email = editedUser.email;
      }

      toast.success("User updated successfully");
    } catch (e) {
      toast.error("Failed to update user");
      console.error("Failed to update user", e);
    }
  }, 1000);

  async function onUpdateUser() {
    if (!editedUser) {
      return;
    }

    let snapshot = $state.snapshot(editedUser);
    await saveUserDebounced(snapshot);
  }

  async function changePassword() {
    let newPassword = $state.snapshot(password);
    if (!currentUserEditApi) {
      return;
    }

    if (newPassword.length < 6) {
      toast.error("Password must be at least 6 characters long");
      return;
    }

    if (newPassword !== $state.snapshot(password2)) {
      toast.error("Passwords do not match");
      return;
    }

    try {
      await currentUserEditApi.editSelfPassword(newPassword);
      toast.success("Password changed successfully");
      password = "";

      if (loginApi) {
        // An email edited in this card is in editedUser, not currentUser.
        await loginApi.loginUser(
          (editedUser ?? currentUser).email,
          newPassword,
        );
      }
    } catch (e) {
      toast.error("Failed to change password");
      console.error("Failed to change password", e);
    }
  }

  async function resetDesktopInstances() {
    if (!userTokenApi) {
      return;
    }

    await userTokenApi.resetSyncToken();
    toast.success("Linked desktop instances reset successfully");
  }

  async function clearSyncState() {
    if (!userSyncApi || !userAdminApi || !userSwitchApi) {
      return;
    }

    await userSyncApi.clearSyncState();

    if (currentUser.permissions.onlineAccount) {
      let fakeUser = { ...currentUser };
      fakeUser.id = 1;
      await userSwitchApi.switchUser(fakeUser);
      await userAdminApi.deleteUser(currentUser);
    } else {
      await userSwitchApi.switchUser(currentUser);
    }

    location.reload();
  }

  onMount(async () => {
    // Not awaited, so the account below loads without waiting for it.
    diskUsageInfoApi?.getDiskUsageInfo().then((info) => (diskUsage = info));

    if (hostApi) {
      isDesktop = await isCurrentPlatformDesktop(hostApi);
    }

    // /users/me on web; on desktop the local user, or the server user for an
    // online account, whose IUserApi is the server's.
    // Falls back to the known account, so an expired session or an unreachable sync server
    // still leaves editable fields. A snapshot, so unsaved edits don't leak into currentUser.
    if (userApi) {
      editedUser = await userApi.getCurrentUser().catch((e) => {
        console.error("Failed to load the current user", e);
        return $state.snapshot(currentUser);
      });
    }
  });
</script>

<Card>
  <CardHeader>
    <CardTitle>Edit current user</CardTitle>
  </CardHeader>
  <CardContent class="flex flex-col gap-5 text-sm">
    {#if editedUser}
      <div class="flex flex-col gap-3">
        <Label for="username">Username</Label>

        <Input
          id="username"
          oninput={onUpdateUser}
          bind:value={editedUser.username}
        />
      </div>
    {/if}
    {#if !isDesktop}
      {#if editedUser}
        <div class="flex flex-col gap-3">
          <Label for="email">Email</Label>

          <Input
            id="email"
            type="email"
            oninput={onUpdateUser}
            bind:value={editedUser.email}
          />
        </div>
      {/if}

      <Separator class="my-2" />

      <div class="flex flex-col gap-3">
        <Label for="password">New password</Label>

        <Input id="password" type="password" bind:value={password} />

        <Label for="password2">Verify new password</Label>

        <Input id="password2" type="password" bind:value={password2} />

        <AsyncButton class="mt-2" onclick={changePassword}>
          Change password
        </AsyncButton>
      </div>

      {#if userTokenApi}
        <Separator class="my-2" />
        <Button
          class="w-full"
          variant="destructive"
          onclick={resetDesktopInstances}
        >
          Reset linked desktop instances
        </Button>
      {/if}
    {:else if currentUser.syncToken}
      <Button class="w-full" variant="destructive" onclick={clearSyncState}>
        Clear sync state
      </Button>
    {/if}

    <Separator class="my-2" />

    {#if diskUsage}
      <div class="flex flex-col gap-3">
        <Label class="font-bold">Total size of stored models</Label>
        <div class="grid grid-cols-2 text-sm">
          <div class="space-y-1 text-left">
            <div>Uncompressed</div>
            <div>Compressed (Stored)</div>
            <div>Savings</div>
          </div>
          <div class="space-y-1 text-right">
            <div>{toReadableSize(diskUsage.size_uncompressed)}</div>
            <div>{toReadableSize(diskUsage.size_compressed)}</div>
            <div>
              {Number(
                ((diskUsage.size_uncompressed - diskUsage.size_compressed) /
                  diskUsage.size_uncompressed) *
                  100,
              ).toFixed(1)}%
            </div>
          </div>
        </div>
      </div>
    {/if}
  </CardContent>
</Card>
