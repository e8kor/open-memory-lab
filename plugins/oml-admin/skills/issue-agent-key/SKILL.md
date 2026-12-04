---
name: issue-agent-key
description: Use when the operator asks to issue, create or set up an Open Memory Lab key for an agent, such as the key the oml plugin keeps in its api_key setting. Runs the oml CLI's issue-agent verb with --out, so the key value goes to an owner-only file and never into this conversation.
---

# Issue an agent key without seeing it

This skill issues the one key an agent needs on an Open Memory Lab server: a contributor key, under a
name the operator chooses, with a submitter grant and a reader grant on one workspace, which is also
the key's default workspace. It runs the `oml` CLI on this machine, under the server and admin key
the CLI already uses, and the server journals the issuance like any other.

The key value must never enter this conversation. The CLI writes it to a file only the operator's
user can read and prints four lines that carry the file's path, not the value. Every rule below
follows from that.

## Rules

- Run `issue-agent` only with `--out`, and never with `--json`: the JSON response carries the value.
- Never read, print or copy the key file, and never run the printed lines yourself.
- Never run another command whose output carries a key value: `oml keys issue` and
  `oml bootstrap claim` print one.
- Never pass `--api-key` on a command line. The CLI takes its server and admin key as one pair,
  from `OML_URL` and `OML_API_KEY` when either is set, else from the credentials
  `oml bootstrap claim` stored. Where those two variables hold an agent's key, prefix step 4's
  command with `env -u OML_URL -u OML_API_KEY` so the stored admin pair applies; if the CLI finds
  no pair, tell the operator and stop.
- Keep the key file outside every repository.

## Steps

1. Ask the operator for anything they have not given:
    - the **key name**, for example `agent-7-laptop`: lowercase letters, digits and hyphens, a
      letter first. It is unique in the tenant and never released, so a reissued key takes a new
      one (`agent-7-laptop-2`). It is not the principal: never derive one from the other.
    - the **principal** the key acts as, for example `crew/agent-7`. Give each agent its own:
      review independence and the reciprocal-approval statistics key on it.
    - the **workspace** the agent will write and recall in, by its name, for example
      `metals-crew`; its id works too. A path such as `universe.procurement.metals-crew` is not a
      name: pass its last segment.
    - whether the key acts for a person, and who (`--user`, the person's name, for example
      `alice`). With `--user` the workspace is optional: the key works in that person's own
      workspace `universe.<user>`, which the first key naming them creates, and a workspace name is
      looked up inside it. A name a shared workspace already holds cannot be a person's. Never
      derive the person from the principal.
    - whether the key belongs to a crew, and which (`--crew`, the crew's name). A key's crew is
      fixed for its life.
    - whether a person rather than an agent holds the key (`--used-by person`).
    - whether the key writes without recall (`--role submitter`): a submitter key holds the
      submitter grant alone and reads only its own memories. Without it the key is a contributor
      and the CLI adds a reader grant beside the submitter grant; say so before you run it.
    - whether the key only reads (`--role reader`): a reader key holds one reader grant on the
      workspace, recalls there and writes nothing, so its plugin hooks and MCP entry only read.
    - what the key **reads through** (`--binding`): `latest`, an agent key's default outside a
      person's own workspace, reads each workspace's newest published release, and a workspace
      that is `protected` or `frozen` with approved claims and no release refuses its reads with
      `release.none_published`; `tip` reads today's approved claims, as every key did before
      releases; `pin` with one `--pin <workspace id>=<label>` per workspace reads that published
      release there. Pass it only if the operator asked, and say which applies before you run
      step 4. The server admits an agent key at `tip` inside or above an in-progress workspace;
      while the tenant has one person, marked `one_person`; and when the issuing key's person is
      an admin person or reviews the workspace, marked `reviewer_tip`. The admin key this skill
      runs under qualifies on any workspace once it is linked to its person; an admin key that
      counts as no person is refused, and `oml keys link-self --person <name> --reason <why>` links it.
      One case calls for a recommendation: when no release of the workspace exists and nobody can
      publish one, a `latest` agent key is refused in a protected or frozen workspace with
      approved claims. Publishing needs a second person who reviews the workspace; the persons
      who merely signed up, each with their own workspace, do not count for that. Ask the
      operator whether a second person reviews the workspace; do not guess. Where none does,
      recommend `--binding tip` and say the key is marked `reviewer_tip` (or `one_person` where
      the tenant has one person), that `oml doctor` names it as `binding.reviewer_tip_key`, and
      that it reads approved claims no release published, so the operator's own approvals reach
      the agent directly. Say too that a `reviewer_tip` key reads as `latest` from the moment the
      person who issued it is no longer an admin person or a reviewer of the workspace, or is
      disabled, with no warning to the agent, and that `oml doctor` then names it as
      `binding.reviewer_tip_lapsed`. `oml doctor`'s `binding.tenant_persons` line gives the person
      count the server reads.
    - **why** the key is issued, one sentence, for example `the nightly digest agent for
      metals-crew`. It goes in `--reason`, is scanned and journalled with the issuance, and a
      second admin person reads it before confirming. Outside a tenant that has only ever had one
      admin person the server refuses an issuance without one (`admin_act.reason_required`); the
      CLI cannot ask for it here, because this conversation is not its terminal.

2. Choose the key file: `$HOME/.config/oml/keys/<principal>`, with each `/` of the principal
   written as `-`, so `crew/agent-7` becomes `crew-agent-7`. If the operator names another path,
   it must be outside any repository. The CLI refuses a path that already exists or holds a quote
   or a newline; ask for another name rather than removing a file.

3. Create the directory, owner-only:

    ```sh
    mkdir -p "$HOME/.config/oml/keys" && chmod 700 "$HOME/.config/oml/keys"
    ```

4. Run the issuance, adding `--user <user>`, `--used-by person`, `--crew <crew>`,
   `--role submitter`, `--role reader` or `--binding <tip|latest|pin>` (with its `--pin` lines)
   only if the operator asked (with `--user`, `--workspace` may be left out):

    ```sh
    oml keys issue-agent agent-7-laptop --principal crew/agent-7 --workspace metals-crew --reason "the nightly digest agent for metals-crew" --out "$HOME/.config/oml/keys/crew-agent-7"
    ```

    Where the tenant has a second admin person the issuance waits on them: stderr ends with
    "waits on another admin" and the act id, and the key authenticates nothing until that person
    confirms it (`oml admin confirm <act id>`, or the console's To do). Tell the operator so,
    with the act id; the file already holds the value, and the next steps hold.

    On success stdout holds two `export` lines, one `claude plugin configure` line and one
    `oml setup claude-code` line, and stderr
    names the key id, its grants and its default workspace. Exit `1` is the server refusing the issuance, with the reason and the rule
    it names, and nothing was issued; `name.taken` means a key of the tenant, live or revoked,
    already has that name, so ask for another; `request.validation` naming `binding` with
    `tip_outside_in_progress` means the issuing key's person is neither an admin person nor a
    person who reviews the workspace, and the workspace is outside every in-progress workspace,
    so offer `latest` or a pin; where the message says the admin key counts as no person, the
    operator links it with `oml keys link-self --person <name> --reason <why>` first.
    Exit `2` is a local failure: a refusal such as an
    existing file or no server configured, where nothing was issued, or one of the two cases at
    the end of this page. Report what the CLI printed and stop; never retry without `--out`.

5. Give the operator the fourth printed line exactly as the CLI printed it, together with the
   key's name and the key id from stderr. Run in a shell on the machine where Claude Code runs
   the agent, it installs the `oml` plugin at the CLI's own release, refuses an admin key, and
   stores the server as the plugin's `url` setting and the key in the system keychain as its
   `api_key` setting; it needs the `oml` CLI there and Claude Code 2.1.285 or later. The plugin's
   tools and its session-start hook both read those settings. It looks like this:

    ```sh
    oml setup claude-code --url 'https://oml.example.com' --key-file '/home/op/.config/oml/keys/crew-agent-7'
    ```

   Where that machine has no `oml` CLI, give the third printed line instead: after
   `claude plugin install oml@open-memory-lab` it stores the same two settings, and it needs
   `jq`. It looks like this:

    ```sh
    jq -n --arg u 'https://oml.example.com' --rawfile k '/home/op/.config/oml/keys/crew-agent-7' '{url: $u, api_key: ($k | rtrimstr("\n"))}' | claude plugin configure oml@open-memory-lab --values-stdin
    ```

   The two `export` lines before them are for the `oml` CLI, another MCP client, or the hook run
   outside the plugin, all of which read `OML_URL` and `OML_API_KEY`; pass them on only if the
   operator wants one of those.

6. Tell the operator to delete the key file only after the line they ran has succeeded,
   and after any `export` line they chose has run: the file is the only copy of the value, and
   the server keeps only its hash.

If the CLI says the key was issued but its value could not be written, the value is lost and the
key is live. Pass on the key's name and id and the remedy the CLI prints, and issue a new key,
under a new name, to a new file.

If the CLI says a key for the principal may have been issued, because no usable answer came back,
it cannot tell whether that key exists, and if it does its value is lost. Pass on what the CLI
printed, and issue a new key, under a new name, to a new file: the operator holds no usable key
either way.
