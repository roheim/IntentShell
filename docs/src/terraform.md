# The terraform module

`modules/terraform/` is a [native module](modules.md#native-binary-modules) that adds
`tf`, on top of Terraform or OpenTofu: short plans, and applies that show what they do and
ask first. It uses `terraform`, else `tofu`; set `TERRAFORM_BIN` to choose.

## Install

Install the `ish-module-terraform` [package](install.md#module-packages), or build it:
`cargo build --release` writes `target/release/ish-module-terraform` next to `ish`.

```console
$ mkdir -p ~/.intentshell/modules/terraform
$ cp target/release/ish-module-terraform ~/.intentshell/modules/terraform/module.bin
$ module enable terraform      # load at every startup
$ tf help
```

## Commands

| Command | What it does |
|---|---|
| `tf plan [OPTIONS] [--json]` | what would change; exit 2 if anything would |
| `tf apply [OPTIONS] [--yes]` | plan, show it, ask, then apply exactly that plan |
| `tf destroy [OPTIONS] [--yes]` | the same for deleting everything |
| `tf drift [--json]` | what was changed outside Terraform; exit 2 if anything |
| `tf state [FILTER] [--json]` | the resources Terraform manages |
| `tf outputs [--json]` | output values, with sensitive ones hidden |
| `tf workspace [NAME]` | list workspaces, or switch |
| `tf check` | formatting and configuration errors |
| `tf init [ARGUMENTS]` | the program's own `init` |

`OPTIONS` are `--var NAME=VALUE`, `--var-file FILE` and `--target ADDRESS`, each as often as
needed, and `--full` for the complete plan.

```console
$ tf apply
ACTION   RESOURCE          DETAIL
replace  aws_instance.web  because of ami
change   aws_s3_bucket.a   tags

1 to replace, 1 to change
workspace: prod
This deletes or replaces 1 resource. Type 'prod' to continue:
```

## Before anything changes

- What is lost comes first in the list. A plan that deletes or replaces something asks for
  the workspace name, any other for a `y`.
- Without a terminal, `--yes` is required, and `--allow-destroy` as well when something is
  deleted or replaced.
- The plan that is applied is the one you saw. If the state has changed meanwhile,
  Terraform refuses it.
- The list names the attributes that change, never their values, which may be secret.
  `--full` prints them the way Terraform does. The saved plan is kept in a directory only
  you can read, and deleted afterwards (after Ctrl-C, by the next plan a day later).

Hook events: `tf:applied WORKSPACE SUMMARY` and `tf:destroyed WORKSPACE SUMMARY`.
`info terraform` shows the program and the workspace. The tests
(`tests/terraform_module_tests.rs`) use a fake `terraform`.
