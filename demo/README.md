# Try ssm-tui without AWS

This folder holds a stand-in for Amazon Web Services (AWS) that runs on your
computer. Use it to try ssm-tui without an AWS account, to test ssm-tui by
hand, and to record a demo that shows no real secret.

**Every value is made up.** Hosts end in `.example.com`, and passwords look
like `demo-only-password-1`. The stand-in keeps its data in memory. Nothing
that you do there reaches AWS, and each start begins with the same data.

## Try it

1. Build ssm-tui: `cargo build --release`
2. Start it: `./demo/try.sh`

`try.sh` starts the stand-in, then ssm-tui, and stops the stand-in when you
quit. It cannot reach real AWS: it forgets the AWS settings of your shell, and
it sends every call to the stand-in. Its arguments go on to ssm-tui:
`./demo/try.sh --service sm`.

`try.sh` starts ssm-tui with the profile `demo`. To start in the second
account, name its profile: `./demo/try.sh --profile demo-prod`. See
[Two accounts](#two-accounts).

You need bash and Python 3.

You can set these environment variables:

| Variable | What it does |
| --- | --- |
| `STAND_IN_OPTIONS` | Options for the stand-in, for example `"--delay 0.3 --with-denied"` |
| `STAND_IN_LOG` | A file that gets one line for each request of ssm-tui |
| `SSM_TUI_BIN` | The ssm-tui to start. Without it, `try.sh` takes the one in `target/release`, then `target/debug`, then on your `PATH` |

## The made-up data

Two products, `shop` and `billing`, live in four environments: `dev`, `qa`,
`uat` and `prod`. All four are in one AWS account, and the environment is a
part of each name. A third product, `ledger`, has an AWS account for each
environment. See [Two accounts](#two-accounts).

The first account holds:

- 29 parameters. For example `/dev/shop/env` (a `.env` file),
  `/dev/shop/feature-flags` (JSON), `/dev/shop/allowed-origins` (a list) and
  `/dev/shop/api-token` (a SecureString). 3 of the 29 belong to `ledger`.
- 9 secrets. For example `dev/shop/db`. One secret is scheduled for deletion,
  and one is binary. 1 of the 9 belongs to `ledger`.
- A history. Most items have several versions, saved by different people,
  from minutes to months ago.
- Differences between the environments, as in real life. For example, `dev`
  has two keys that `qa` does not have yet.

## Two accounts

Some teams keep each environment in its own AWS account, with the same names
in each. The stand-in plays two accounts, so that you can try that too:

| Account | Profile in `try.sh` | Access key id | What it holds |
| --- | --- | --- | --- |
| First, `123456789012` | `demo` | `testing` | `shop`, `billing`, and the dev values of `ledger` |
| Second, `210987654321` | `demo-prod` | `second-testing` | Only the production values of `ledger` |

The product `ledger` has the same four names in both accounts:

- `/ledger/env`, a `.env` file
- `/ledger/feature-flags`, JSON
- `/ledger/api-token`, a SecureString with the key `alias/ledger-key`
- the secret `ledger/db`, JSON

The values differ, as in real life. The hosts are different, `/ledger/env` has
two keys only in dev and one key only in production, and other people saved
the versions in each account.

Both accounts are the same stand-in at the same address. The access key id
that signs a request chooses the account: an id that starts with `second` is
the second account, and every other id is the first. The stand-in does not
check the secret key.

`try.sh` writes the two profiles into a config file in its temporary folder
and points `AWS_CONFIG_FILE` at it. It puts no key in the environment, because
a key there would win over both profiles. `AWS_ENDPOINT_URL` still sends every
call of every profile to the stand-in. A profile of your own is not in that
file, so `./demo/try.sh --profile yours` gets no keys and cannot reach AWS.

The switches of the stand-in hold for both accounts: `--delay`, `--throttle`,
and `expire` and `delay` of the control address. `--with-denied` adds its two
items to the first account only.

## The stand-in

`try.sh` starts the stand-in for you. A test or a script can also start it:

```sh
python3 demo/mock_aws.py --port 5201
```

It listens on `127.0.0.1` only. It prints one line for each request: the
operation, then the request as JSON. A request to the second account has
`@second` after the operation, for example `GetParameter@second {"Name": "/ledger/env"}`.

| Option | What it does |
| --- | --- |
| `--port N` | The port to listen on. The default is 5201. `0` takes any free port |
| `--delay SECONDS` | Waits before each answer, so that you see how ssm-tui shows loading |
| `--with-denied` | Adds one parameter and one secret that answer `AccessDeniedException` |
| `--throttle N` | Answers the first N `GetParameters` calls with `ThrottlingException` |
| `--quiet` | Prints no line for a request |

The stand-in answers what ssm-tui asks of Parameter Store, Secrets Manager and
the Security Token Service (STS). It applies the rules of AWS that matter for
ssm-tui. For example, a SecureString that you save without a key gets the key
`alias/aws/ssm`.

Any item with `denied` in its name answers `AccessDeniedException` when you
read or write it.

## The control address, for tests

To set a scene, send JSON with POST to `/__control`:

| Request | What it does |
| --- | --- |
| `{"action": "change", "kind": "parameter", "name": "/dev/shop/env", "value": "X=1", "user": "arn:aws:iam::123456789012:user/leo"}` | Writes a new version, as if a colleague had saved it. `kind` is `parameter` or `secret`. You can leave out `user` |
| `{"action": "expire"}` | Makes every AWS call fail with `ExpiredTokenException` (STS says `ExpiredToken`), until `{"action": "renew"}` |
| `{"action": "delay", "seconds": 2}` | Changes the wait before each answer |
| `{"action": "state"}` | Returns all the stored data of one account as JSON |

`change` and `state` are about the first account. To change or see the second
account, add `"account": "second"`:

```sh
curl http://127.0.0.1:5201/__control -d '{"action": "change", "account": "second", "kind": "parameter", "name": "/ledger/env", "value": "X=1"}'
```

For example:

```sh
curl http://127.0.0.1:5201/__control -d '{"action": "expire"}'
```

With `try.sh`, give the stand-in a port first, so that you know the address:
`STAND_IN_OPTIONS="--port 5201" ./demo/try.sh`

## Record the demo picture

`record_demo.py` plays the steps in `demo_scenario.py` against the stand-in
and writes them as `docs/demo.gif`, the picture at the top of the README:

```sh
cargo build --release
python3 demo/record_demo.py
```

It needs Python 3 with Pillow, tmux and the DejaVu fonts. To change what the
picture shows, change the steps in `demo_scenario.py` and record again.
`--frames-dir DIR` also saves every frame as a picture, so that you can look
at each one. `python3 demo/record_demo.py --help` lists all options. No real
secret can get into the picture: the script starts ssm-tui with made-up keys
and the address of the stand-in only.

## Tests

```sh
python3 demo/test_mock.py
```

The tests need no build and no AWS account. They start the stand-in on a free
port, and they run `try.sh` with a pretend ssm-tui.
