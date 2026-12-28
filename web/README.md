# Mesh Organiser Web

Mesh Organiser Web runs in a browser and supports multiple users and shares. Desktop sync is paused.

## Setup

Mesh organiser web makes use of the Docker Engine. See [the installation page on the Docker docs](https://docs.docker.com/engine/install/) for how to install Docker on your server if you have not done so already. Mesh Organiser web supports both x86_64 and aarch64 hosts.

Mesh organiser web expects you to route it through a reverse proxy to serve to the public. Please refer to for example [Traefik](https://doc.traefik.io/traefik/) or [Ngnix](https://nginx.org/en/).

### Docker Compose

`compose.yaml`:

```yaml
services:
  mesh-web:
    image: ghcr.io/tanguille/mesh-organiser:latest
    container_name: mesh-organiser
    environment:
      - APP_CONFIG_PATH=/cfg/config.json
      #- LOCAL_ACCOUNT_PASSWORD=${LOCAL_ACCOUNT_PASSWORD}
      #- SERVER_PORT=3000
      #- ALLOW_INSECURE_COOKIES=true
    volumes:
      - ${DATA}:/cfg
    ports:
      - 35385:3000
    restart: unless-stopped
networks: {}
```

### .env

`.env`:

```ini
LOCAL_ACCOUNT_PASSWORD=changeme
DATA=/path/to/storage/folder
```

Save the example files as `compose.yaml` and `.env` in the same folder. Set `DATA` to your storage directory. Generate a private password (for example, with `openssl rand -hex 64`), set `LOCAL_ACCOUNT_PASSWORD` in `.env`, and uncomment its entry under `environment` in `compose.yaml` so the container receives it.

If you reach the server over plain HTTP (by IP or hostname, not localhost and not through an HTTPS reverse proxy), uncomment `ALLOW_INSECURE_COOKIES=true` under `environment`, or browsers will drop the login cookie and login will appear to do nothing.

Mesh organiser web makes use of a local account as entrypoint for server admins. It is important you do not use the default local account for model organisation. Use the local account only to create and/or manage other accounts in the settings. If you want to give access to user management to other accounts, under the user edit menu you will find an `Admin user` flag.

On each startup, the server resets the local administrator password to the supplied value. If the variable is unset, it generates a random password and keeps it out of the logs.

After you started the mesh organiser web server (with for example `docker compose up -d`), navigate to where the server is hosted in a web browser. You will be greeted with a login screen. Log in with the following credentials:

- Username: `local@noemail.com`
- Password: the value passed to the container through `LOCAL_ACCOUNT_PASSWORD`

Create a new user in the settings using the local account. Optionally edit this new user and give it the `Admin user` flag. Then log out of the local account, and into your newly created account. You are now ready to use Mesh Organiser Web!

On a phone, open the server in Chrome and choose **Install app** (or **Add to home screen**) from the menu. The library then opens full screen from its own icon.

### Environment variables

| Key                    | Value                                        | Default    | Required |
| ---------------------- | -------------------------------------------- | ---------- | -------- |
| APP_CONFIG_PATH        | Path to the server configuration             | -          | Yes      |
| LOCAL_ACCOUNT_PASSWORD | Password for the `local@noemail.com` account | Random key | No       |
| SERVER_PORT            | Port to host Mesh Organiser Web on           | 3000       | No       |
| ALLOW_INSECURE_COOKIES | Allow cookies without Secure over plain HTTP | false      | No       |

### Single sign-on (OpenID Connect)

Users can sign in through an identity provider such as Authentik, Authelia, Keycloak or Pocket ID, next to the password login. Create a confidential client at the provider with the callback URL below, then set these variables and restart:

| Key                | Value                                                                      | Required |
| ------------------ | -------------------------------------------------------------------------- | -------- |
| OIDC_ISSUER_URL    | Issuer, exactly as in the provider's `.well-known/openid-configuration`    | Yes      |
| OIDC_CLIENT_ID     | Client id                                                                  | Yes      |
| OIDC_CLIENT_SECRET | Client secret                                                              | Yes      |
| OIDC_REDIRECT_URL  | Public callback URL: `https://mesh.example.com/api/v1/login/oidc/callback` | Yes      |
| OIDC_ALLOWED_GROUP | Only members of this group may sign in through the provider                | No       |

Put them in the same `environment:` list as the variables above. The login page then shows "Sign in with SSO".

**Accounts are linked, not created.** An administrator creates the account first. The first sign-in links it when the provider sends the same email address with `email_verified: true`. After that the link stays, even if either address changes. The `local@noemail.com` account is never linked.

> [!WARNING]
> Mesh Organiser trusts the provider's `email_verified`. Anyone who can make the provider send another person's address as verified can take over that person's account, as long as it is not linked yet.

- **Authentik** sends `email_verified: false` by default. Add an email scope mapping that returns `true`, but only if your users cannot change their own email address in Authentik.
- **Keycloak** needs a group membership mapper for `groups`. It sends `/group` unless you turn off "Full group path".
- **Groups** are checked when signing in. Removing someone from the group does not end a session they already have, and does not block their Mesh Organiser password.
- **Users can change their own Mesh Organiser email address**, so someone can enter a colleague's address before that colleague's first sign-in and receive their link. To undo a link, or to link a user you recreated at the provider, stop the server and run `DELETE FROM user_identities WHERE identity_user_id = <user id>;` on `db.sqlite`.
- **Serve Mesh Organiser at the root of its host** (`https://mesh.example.com/`, not `https://example.com/mesh/`). After a sign-in the server sends the browser to `/` or `/login`.
- **A provider with a private certificate authority:** mount a PEM file that has your CA certificate and the public root certificates, and set `SSL_CERT_FILE` to its path. The file replaces the built-in root certificates.

### Configuration

After booting the server, in your data folder will be a config.json. This file allows configuration of the behaviour of the server. Not all parameters are relevant, as the same configuration file is shared with the desktop version. Below will only contain relevant parameters:

```json
{
  // Path to data folder. Default is the same folder as your config.json file.
  "data_path": "",
  // Color of generated thumbnails on your server. These thumbnails will be shared across all users, regardless of their own theme or preview settings.
  "thumbnail_color": "#EEEEEE",
  // If a .3mf thumbnail failed to generate for whatever reason, fall back on the included thumbnail.
  "fallback_3mf_thumbnail": true,
  // If a .3mf contains a pre-generated thumbnail, use this image instead of generating an image of the model.
  "prefer_3mf_thumbnail": true,
  // Max amount of parralel processes this server spawns synchronously.
  "core_parallelism": 4,
  // If a .gcode file contains a pre-generated thumbnail, use it.
  "prefer_gcode_thumbnail": true,
  // Specify rotation of the generated thumbnails [X, Y, Z]. X rotation moves the camera side to side (with +X moving right), Y rotation moves the camera up and down (with +Y moving up), Z rotation spins the camera (with +Z spinning clockwise).
  "thumbnail_rotation": [35, 30, 0]
}
```

### Model site search

The import page can search model sites such as Printables, Thingiverse and Cults3D. The server makes the searches, so the sites see the server's address, not the browser's. Printables, MakerWorld and the other sites without a key can be searched as is. Thingiverse, MyMiniFactory and Cults3D need a key of your own, which you set in the server's `config.json`, next to the parameters above:

```json
{
  // Thingiverse app token, from https://www.thingiverse.com/apps/create
  "thingiverse_token": "",
  // MyMiniFactory API key, from https://www.myminifactory.com/settings/developer/application
  "myminifactory_api_key": "",
  // Cults3D nick and API key, from https://cults3d.com/en/api/keys
  "cults3d_username": "",
  "cults3d_api_key": ""
}
```

The keys are stored unencrypted in the file and are shared by every user of the server. No API route returns them. Restart the server after editing the file.

Each browser keeps its own on/off choice of sites. Only Thingiverse results import directly; a result of any other site opens its page in a new tab. The server downloads and imports a Thingiverse result inside one request, so a large model can run past your reverse proxy's timeout, the same as a large upload.
