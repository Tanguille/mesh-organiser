export interface UserPermissions {
  admin: boolean;
  sync: boolean;
  onlineAccount: boolean;
}

export interface User {
  id: number;
  username: string;
  email: string;
  created: Date;
  permissions: UserPermissions;
  syncUrl: string | null;
  syncToken: string | null;
  lastSync: Date | null;
}

export function createUserInstance(
  id: number,
  username: string,
  email: string,
  created: string,
  permissions: string[],
  syncUrl: string | null,
  syncToken: string | null,
  lastSync: string | null,
): User {
  const perms: UserPermissions = {
    admin: false,
    sync: false,
    onlineAccount: false,
  };

  permissions.forEach((perm) => {
    switch (perm) {
      case "Admin":
        perms.admin = true;
        break;
      case "Sync":
        perms.sync = true;
        break;
      case "OnlineAccount":
        perms.onlineAccount = true;
        break;
    }
  });

  return {
    id,
    username,
    email,
    created: new Date(created),
    permissions: perms,
    syncUrl,
    syncToken,
    lastSync: lastSync ? new Date(lastSync) : null,
  };
}

// Users the "Local Sync" dialog may link to an online account. Online-only users already live
// on the server. A leftover sync token must not hide a user: linking overwrites it, and hiding
// it would leave the local library with no way to be synced.
export function linkableUsers(users: User[]): User[] {
  return users.filter((u) => !u.permissions.onlineAccount);
}

export function newlyCreatedUser(
  id: number,
  username: string,
  email: string,
): User {
  return createUserInstance(
    id,
    username,
    email,
    new Date().toISOString(),
    [],
    null,
    null,
    null,
  );
}

export function permissionsToStringArray(
  permissions: UserPermissions,
): string[] {
  const perms: string[] = [];

  if (permissions.admin) {
    perms.push("Admin");
  }

  if (permissions.sync) {
    perms.push("Sync");
  }

  if (permissions.onlineAccount) {
    perms.push("OnlineAccount");
  }

  return perms;
}

export const IUserApi = Symbol("IUserApi");
export const ISwitchUserApi = Symbol("ISwitchUserApi");
export const IAdminUserApi = Symbol("IAdminUserApi");

export interface ISwitchUserApi {
  getAvailableUsers(): Promise<User[]>;
  switchUser(user: User): Promise<void>;
}

export interface IAdminUserApi {
  getAllUsers(): Promise<User[]>;
  addUser(username: string, email: string, password: string): Promise<User>;
  deleteUser(user: User): Promise<void>;
  editUser(user: User): Promise<void>;
  editUserPassword(user: User, newPassword: string): Promise<void>;
}

export interface IUserApi {
  getCurrentUser(): Promise<User>;
  isAuthenticated(): Promise<boolean>;
}

export const IUserLogoutApi = Symbol("IUserLogoutApi");

export interface IUserLogoutApi {
  logoutCurrentUser(): Promise<void>;
}

export const IUserLoginApi = Symbol("IUserLoginApi");

export interface IUserLoginApi {
  loginUser(email: string, password: string): Promise<void>;
  isOidcEnabled(): Promise<boolean>;
}

export const IUserManageSelfApi = Symbol("IUserManageSelfApi");

export interface IUserManageSelfApi {
  editSelf(user: User): Promise<void>;
  editSelfPassword(newPassword: string): Promise<void>;
}

export const IUserTokenApi = Symbol("IUserTokenApi");

export interface IUserTokenApi {
  resetSyncToken(): Promise<string>;
  openMeshOrganiserDesktopWithToken(): Promise<void>;
}
