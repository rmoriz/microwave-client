# Users, groups and ACL administration

- Date: 2026-12-03
- Status: approved in conversation (dedicated `microwave-client-admin` crate)
- Scope: full knife parity for the user/group/ACL command surface
- References: `../knife/lib/chef/knife/{user,group,acl,org}_*.rb`,
  `../chef/lib/chef/user_v1.rb`, `../chef/lib/chef/key.rb`,
  `../chef/lib/chef/org.rb`

## Intent

`mwc` currently manages org-scoped objects but not the server administration
surface: global users, organization groups and object ACLs. Operators still
need Ruby knife for account lifecycle, key rotation, invitations and
permission changes. This closes that gap with the same command names and
endpoints, using the existing signed API client and editor.

The user commands target the Chef server root (`https://chef.example`), not an
organization. Groups, invitations and ACLs are organization-scoped.

## Goals

- Global users: list, show, create, edit, delete, password, reregister,
  dissociate.
- User keys: list, show, create, delete, edit.
- Organization invitations: list, add, rescind.
- Organization membership: `org user add/remove` with `--admin`, and user
  deletion/dissociation.
- Groups: list, show, create, destroy, add, remove.
- ACLs: show, add, remove, bulk add, bulk remove.
- Reuse the exact Knife validation and safety rules for protected groups,
  member types, permissions and object types.
- Keep secrets out of logs; private keys are written only to an explicit file
  or stdout.

## Non-goals

- Full organization CRUD (`org create/edit/delete/list/show`). Only
  `org user add/remove` is included because it is part of user membership.
- Users' external identity-provider configuration beyond
  `recovery_authentication_enabled`.
- Signing with anything other than 1.3, encrypted keys, FIPS.
- Windows.

## Constraints

- Root requests use the same credentials as org requests, signed with the
  superuser key. The root base strips only a trailing `/organizations/<org>`
  from `chef_server_url`; any other path prefix is preserved
  (`https://host/chef/organizations/acme` → `https://host/chef`). An explicit
  `chef_server_root` (top-level or `knife[:chef_server_root]`) wins.
- The normal `Session::api()` remains org-scoped. Add
  `Session::root_api()` with the same bastion proxy, TLS and signing setup.
- User keys use the root base; client keys keep the org base. Generalize the
  existing `commands/key.rs` rather than duplicating the key protocol.
- `UserV1` reregister only works against API version 0. Set
  `x-ops-server-api-version: 0` for that request and surface a clear error on
  406.
- ACLs use `?detail=granular`; updates go to
  `/<type>/<name>/_acl/<perm>` with `{ "<perm>": <ace> }`.
- Passwords and private keys are never printed unless requested; `--file`
  writes with 0600.

## Approaches considered

1. **Everything in the CLI crate (original draft).** Rejected: `microwave-client`
   is already the largest crate (~5.7k lines); the ACL rules, root-URL
   derivation, user/group payloads and the user-vs-client key actor are
   testable domain logic, not clap/editor plumbing.
2. **Separate crates per domain (`user`, `group`, `acl`).** Rejected: they
   share the ACE types, permission set and root context; three crates would be
   plumbing without isolation.
3. **One `microwave-client-admin` crate for the domain logic, with thin CLI
   command modules (chosen).** Matches the existing crate-per-domain layout
   (`data-bag`, `cookbook`, `bootstrap`, `ssh`) and keeps HTTP orchestration,
   editor and output in the CLI crate.

## Crate layout

New workspace member `crates/microwave-client-admin`:

| Module | Contents |
|---|---|
| `acl.rs` | object/member/permission enums, granular ACE merging, `/_acl/<perm>` payloads, protected members, bulk name selection (regex) |
| `user.rs` | user create/update bodies, keygen flags, API v1→v0 fallback decision, password/external-auth body |
| `group.rs` | member types, name rule, protected groups, actor merge for `PUT /groups/NAME` |
| `key.rs` | `Actor::{Client, User}` and the `…/keys` path builder |
| `org.rs` | association-request paths and accept/rescind bodies |
| `error.rs` | `AdminError` (validation/config/usage) |
| `lib.rs` | re-exports |

The crate is transport-agnostic: it builds paths (via
`microwave_client_api::url::object_path`) and JSON payloads and validates
input, but never creates an HTTP client, reads config or talks to the editor.
That keeps its tests free of wiremock and lets the CLI reuse the existing
`emit`/`print_value`/editor flows.

Stays in `crates/microwave-client`:

- `commands/user.rs`, `commands/group.rs`, `commands/acl.rs`, `commands/org.rs`
  (clap args, confirmation, editor, output, HTTP calls).
- `Session::root_api()` / `Session::org_api(org)` (clone the config, swap the
  server URL, build an `ApiClient`; cached like `api`).
- Generalizing `commands/key.rs` to accept `Actor` from the admin crate.

Stays in `crates/microwave-client-config`:

- `Config::chef_server_root()` — explicit `chef_server_root`
  (top-level or `knife[...]`) wins, otherwise strip a trailing
  `/organizations/<org>` from `chef_server_url` and keep any other path prefix.
  Unit-tested there, next to the other URL handling.

`microwave-client-api` is unchanged.

## Design

### Root API

`Session::root_api()` clones the resolved `Config`, replaces
`chef_server_url` with `Config::chef_server_root()` (only the trailing
organization segment is removed; other prefixes stay), and builds an
`ApiClient` with the same proxy/bastion/TLS settings. A malformed URL is a
configuration error. `root_api` is cached like `api`.

`Session::org_api(org)` points at `root + /organizations/<org>` and is used
when a command names an org explicitly (`org user`, admin-group checks across
orgs). Commands that operate on the configured organization continue to use
the normal `api`.

`user show/create/edit/delete/password/reregister` and `user key` use
`root_api`. `user list` and invitations are org-scoped. `group` and `acl` use
the normal org `api`.

### Users

| Command | Endpoint(s) | Notes |
|---|---|---|
| `user list [-w] [-a]` | org `GET /users`, `?verbose=true` with `--all-users` | list org members or full hashes |
| `user show USER [--with-orgs]` | `GET /users/USER`, `GET /users/USER/organizations` | editor/output |
| `user create USER --email … --password …` | `POST /users` | optional names, keygen, `--file`, `--user-key`, `--prevent-keygen`, `--orgname` |
| `user edit USER` | `GET`/`PUT /users/USER` | editor |
| `user delete USER [-R] [--no-disassociate-user]` | root user + org memberships | confirmation; admin-group safety |
| `user password USER [PASSWORD] [--enable-external-auth]` | `GET`/`PUT /users/USER` | password or external auth toggle |
| `user reregister USER [-f FILE]` | `PUT /users/USER` API v0 `private_key=true` | output key |
| `user dissociate USERS…` | `DELETE /organizations/ORG/users/USER` | confirmation |
| `user key …` | root `/users/USER/keys` | same protocol as client keys |
| `user invite list/add/rescind` | org `/association_requests` | add/rescind usernames; `rescind --all` |

User create body: `username`, `display_name`, `first_name`, `last_name`,
`email`, `password`, optional `create_key`/`public_key`. `--file` is checked
writable before the POST. With `--orgname`, create the association request and
accept it:
`POST /organizations/ORG/association_requests` → `PUT
/users/USER/association_requests/ID {response:"accept"}`.

User delete: confirm, then:
- with `--no-disassociate-user`, skip org membership and admin-group checks
  entirely and delete the global user;
- otherwise fetch `/users/USER/organizations`; for each org use
  `org_api(ORG)` to check the `admins` group. If the user is an admin and `-R`
  is absent, fail listing the orgs. With `-R`, remove the user from each
  `admins` group unless that would leave it empty. Then disassociate the user
  from each org (`DELETE /organizations/ORG/users/USER`) and delete the root
  user.

User create/update uses API version 1 and retries with version 0 on a
406/400 version rejection, matching `UserV1`. `password`/`edit` use the
configured version; `reregister` is fixed to version 0.

Password: either `USER PASSWORD` or `USER --enable-external-auth`; set
`password` and `recovery_authentication_enabled` accordingly, then PUT.

### User keys

Generalize `commands/key.rs` to take `microwave_client_admin::key::Actor`:
`Actor::Client` (org base, `clients/NAME/keys`) and `Actor::User` (root base,
`users/NAME/keys`). The key endpoints, key name/expiration and private-key
output otherwise match the existing client key commands. `user key list/show/
create/delete/edit` gets the same flags, with long-only aliases where they
collide with globals.

### Organizations and membership

`org user add ORG USER [--admin]`:
- `POST /organizations/ORG/association_requests {user}`;
- accept with `PUT /users/USER/association_requests/ID {response:"accept"}`;
- `--admin` adds the user to the `admins` and `billing-admins` groups.

404/409 behavior: an already-associated user (409) is reported as such and is
not an error. `org user remove ORG USER` uses the org group/member removal
logic; `--force-remove-from-admins` removes the user from `admins` when needed.

### Groups

| Command | Endpoint |
|---|---|
| `group list` | `GET /groups` (filter 32-hex USAGs) |
| `group show NAME` | `GET /groups/NAME` |
| `group create NAME` | `POST /groups {groupname}` |
| `group destroy NAME` | `DELETE /groups/NAME` (confirm) |
| `group add TYPE NAME GROUP` | `GET`/`PUT /groups/GROUP` |
| `group remove TYPE NAME GROUP` | `GET`/`PUT /groups/GROUP` |

Member types: `client`, `group`, `user`. Validate the member and group names
with the Knife name rule (`[-[:alnum:]_.]+`). Member existence is checked
against the configured organization: `/clients/NAME`, `/users/NAME` (org
membership API) or `/groups/NAME`. The `users` group cannot be modified.
`group destroy` refuses `admins`, `billing-admins`, `clients` and `users`.
Group PUT body contains `groupname`, `orgname` (if present), and
`actors: {users, clients, groups}`.

### ACLs

Object types: `clients`, `containers`, `cookbook_artifacts`, `cookbooks`,
`data`, `environments`, `groups`, `nodes`, `roles`, `policies`,
`policy_groups`.

Member types: `client`, `group`, `user`. Permissions: `create`, `read`,
`update`, `delete`, `grant`.

| Command | Behavior |
|---|---|
| `acl show TYPE NAME` | `GET /TYPE/NAME/_acl?detail=granular`; remove redundant `actors` when detailed keys exist |
| `acl add TYPE NAME OBJECT PERMS` | add member to each permission ACE, PUT `/_acl/PERM` |
| `acl remove …` | remove member, PUT |
| `acl bulk add/remove … REGEX PERMS` | list object type, select names by regex, confirm, apply |

Member/key selection:
- `client`/`user`: use `clients`/`users` when present, else `actors`.
- `group`: `groups`.
- Validate the member exists in the configured organization before mutating
  (org `/users`, `/clients`, `/groups`), not just globally.
- `acl add` accepts only `client`/`group` (Knife best practice); `remove`
  accepts `client`/`group`/`user`.
- Refuse to bulk-modify `containers` and `groups`.
- Refuse to remove `pivotal` (client/user) or the `admins` group from `grant`.
- Bulk name matching is a regex over the object list; no match → message, exit
  0; zero objects after confirmation is not an error.

### Output, confirmation and exit codes

- Use the existing `emit`/`print_value` helpers; summaries match Knife's
  headings where practical.
- Destructive operations (`delete`, `destroy`, `dissociate`, bulk ACL, group
  removal) confirm unless `-y`; detail on stderr.
- 404s become actionable messages; 403s mention superuser rights.
- Keep exit code 1 for runtime/API/usage; no new codes.

### Security

- Private keys: write only to `--file` (0600) or stdout when no file is given;
  never log.
- Passwords: accepted on argv only for Knife parity; recommend
  `--prompt-for-password`; never echo them.
- `--all-users` output may contain emails; that is the command's purpose.
- ACL changes require confirmation in bulk; no implicit changes.

## Testing

- `microwave-client-config` unit tests: root URL derivation from org URLs
  (path prefix/port) and explicit `chef_server_root`.
- `microwave-client-admin` unit tests (no HTTP):
  - API v1→v0 fallback for user create/update;
  - user body construction and keygen/public-key flags;
  - key actor endpoint selection;
  - group actor merge and USAG filtering;
  - ACL ACE merging for `actors` vs `users`/`clients`, permission validation,
    member-type restrictions and protected members;
  - bulk regex selection.
- `microwave-client` integration with wiremock:
  - user list (org) / show (root) / create (v1→v0) / edit / delete
    (`-d` skips admin checks) / password / reregister;
  - user key list/create/delete;
  - invites list/add/rescind;
  - org user add/remove;
  - group create/show/add/remove/destroy (including protected group names);
  - ACL show/add/remove/bulk;
  - root vs org request path assertions;
  - 403/404 messages; no secrets in stdout/stderr unless requested.
- Optional live test, env-gated.

## What is left to the builder

- Exact prompt wording and whether password prompts hide input (no rpassword
  dependency in this cut).
- Whether `user delete` implements every Knife admin-group edge case or the
  documented subset.
- Whether `org user remove --force-remove-from-admins` is in the first cut.
- Pagination/`all_users` shape details against older servers.
