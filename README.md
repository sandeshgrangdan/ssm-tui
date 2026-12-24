# ssm-tui

AWS Parameter Store and Secrets Manager in your terminal: browse, edit, compare and promote, without leaving the keyboard.

<p align="center"><img src="docs/demo.gif" alt="ssm-tui in a terminal: browsing parameters, history, compare and promote, with made-up data" width="900"></p>

## What you can do

- **Parameter Store:** list, filter by name or content, sort, add, edit in your editor, delete.
- **Secrets Manager:** the same, with a key/value form. Values stay hidden until you press `v`.
- **History and diff:** every version, what changed, who changed it and when. Restore an old version.
- **Safe saves:** every change is shown before it is saved. If a colleague saved in the meantime, you are asked what to do. Their work is never overwritten without asking.
- **Compare and promote:** compare an item with its twin in another environment or another AWS account, key by key. Promote the keys you tick, in either direction.
- **Duplicate:** copy an item to a new name, for example from `/dev/shop/env` to `/qa/shop/env`, in this account or in another one.
- **Copy:** the whole value, one key, the name or the ARN.
- **Production marks:** production items are marked in red, and a change to one asks you to type its name.
- **Read-only mode:** start with `--read-only` and nothing can be changed.

## Install

Linux and macOS:

```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/sandeshgrangdan/ssm-tui/releases/download/v0.2.2/ssm-tui-installer.sh | sh
```

Windows (PowerShell):

```powershell
powershell -c "irm https://github.com/sandeshgrangdan/ssm-tui/releases/download/v0.2.2/ssm-tui-installer.ps1 | iex"
```

With npm (needs [Node.js](https://nodejs.org); downloads the ready-made program for your system):

```bash
npm install -g ssm-tui
```

With Cargo (builds from source, needs [Rust](https://www.rust-lang.org/tools/install)):

```bash
cargo install --locked ssm-tui
```

From source:

```bash
git clone https://github.com/sandeshgrangdan/ssm-tui.git
cd ssm-tui
cargo build --release
./target/release/ssm-tui
```

The [releases page](https://github.com/sandeshgrangdan/ssm-tui/releases/latest) also has an archive for each system and an MSI for Windows.

## Try it without AWS

After the "From source" steps above:

```bash
./demo/try.sh
```

This starts ssm-tui against a stand-in for AWS on your computer. Every value is made up and nothing reaches AWS. It needs Rust (for the build), bash and Python 3. See [demo/README.md](demo/README.md).

## Start

```bash
ssm-tui                               # default profile and region, opens Parameter Store
ssm-tui -p my-profile -r us-east-1    # pick an AWS profile and a region
ssm-tui --service sm                  # open Secrets Manager first
ssm-tui -p shop-prod --read-only      # look, change nothing
```

| Option | What it does |
| --- | --- |
| `-p`, `--profile <PROFILE>` | The AWS profile to use |
| `-r`, `--region <REGION>` | The AWS region to use |
| `-s`, `--service <ps\|sm>` | The service to open first: Parameter Store (`ps`) or Secrets Manager (`sm`) |
| `--no-mouse` | Start with the mouse off, so that dragging selects text |
| `--prod` | Mark everything in this session as production |
| `--read-only` | Refuse every key that adds, edits or deletes |

You need:

- **AWS credentials** that the AWS SDK can find: environment variables, a profile, or a single sign-on login. You need the AWS CLI only to sign in with single sign-on (`aws sso login`).
- **A terminal editor.** ssm-tui opens the one in `$EDITOR`, and `vim` when it is not set.

The top-right corner shows the account, the region and who is signed in, so you always know where you are.

## Keys

| Key | What it does |
| --- | --- |
| `Tab` | Switch between Parameter Store and Secrets Manager |
| `j` `k` | Move in the list. `h` `l` choose the list or the value |
| `/` | Filter the list. `Esc` in the list takes the filter off |
| `e` or `Enter` | Edit the selected item. The change is shown before it is saved |
| `a` | Add a parameter or a secret |
| `Ctrl-d` | Delete, after you type the name |
| `v` | Show or hide the value of a secret |
| `H` | History: versions, changes, who and when |
| `C` | Compare with another environment or account, then promote |
| `D` | Duplicate under a new name |
| `y`, `c` | Copy the whole value, or open the copy menu |
| `r` | Reload the list |
| `Ctrl-c` | Quit |

Press `?` for all keys. It works in the lists and in the history, compare and copy views.

## Permissions

ssm-tui calls only these AWS actions. Allow the ones for what you do.

| To do this | Parameter Store (`ssm:`) | Secrets Manager (`secretsmanager:`) |
| --- | --- | --- |
| Read | `DescribeParameters`, `GetParameters`, `GetParameter` | `ListSecrets`, `DescribeSecret`, `GetSecretValue` |
| See the history | `GetParameterHistory` | `ListSecretVersionIds` |
| Write | `PutParameter`, `DeleteParameter` | `CreateSecret`, `PutSecretValue`, `UpdateSecret`, `DeleteSecret`, `RestoreSecret`, `TagResource` |

- `sts:GetCallerIdentity` shows who is signed in. It needs no permission.
- `TagResource` is only needed to duplicate a secret that has tags.
- Values encrypted with the AWS managed keys need nothing extra.
- With your own KMS key you also need `kms:Decrypt` to read a SecureString or a secret, `kms:Encrypt` to write a standard SecureString, and `kms:GenerateDataKey` to write an advanced SecureString or a secret.

If a permission is missing, ssm-tui shows the AWS error as a message and keeps running.

## Safety notes

- **Editing uses a temporary file.** The value is written to a file in the system's temporary folder. On Linux and macOS only you can read it. The file is removed when the editor closes.
- **`--read-only` guards against slips.** It does not replace IAM. For real protection, use a role that cannot write.
- **Parameter values are read when the list loads,** SecureString included, and shown when you select one. Secret values are read only when you ask.

**Note**: This project is not suitable for production use. It's designed strictly for educational purposes.

## More

- [Guide](docs/guide.md): every view, key and rule, limits, troubleshooting and how to develop.
- [Changelog](CHANGELOG.md): what is new in each version.
- Licence: [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), as you prefer.
