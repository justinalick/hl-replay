# Bring your own testnet signer

The replay package, account recorder and market data reader work without credentials. Signing is an optional, local rehearsal. There is no exchange write path. Never provide a master wallet key, a funded wallet key or a production secret. Use a dedicated disposable testnet agent. Do not paste a key into an issue, an example, a command argument or a repository file.

Install from the repository root in a Python 3.11+ virtual environment with Rust available.

```sh
python -m pip install './live[signing]'
```

## Select a provider

Pass one of these descriptors to the same Signer constructor. A descriptor contains a location, never the secret.

| Provider | Use |
|---|---|
| `Provider()` | Generate a throwaway key in the worker. This is the default. |
| `Provider.env()` | Read HYPERGHOST_TESTNET_AGENT_KEY from the process environment. |
| `Provider.env("MY_TESTNET_AGENT")` | Use an existing environment variable chosen by the operator. |
| `Provider.file("~/.config/hyperghost/testnet.key")` | Read a local 32-byte hex key with an optional 0x prefix. Use a regular file owned by your user with mode 0600 inside a private directory. Symlinks are refused. |
| `Provider.factory("my_signing_backend:open_wallet")` | Load a trusted, installed Python factory in the worker. Use this for external custody or a secret manager. |

File and environment sources require exactly 64 hexadecimal digits after an optional 0x prefix. The file may end with a newline. Environment variables are inherited by subprocesses. Prefer a restricted file or an external backend on shared systems. The worker runs under your OS account and is not a hardware security boundary.

## Example

Save the following in a Python file outside the checkout. Set HG_ACCOUNT to the public trading account address and HG_AGENT_ADDRESS to the expected public signing address. Have your secret manager populate HYPERGHOST_TESTNET_AGENT_KEY. Running the script checks the signer identity without constructing or sending an order.

```python
import os
from pathlib import Path
from tempfile import TemporaryDirectory

from hg_live.gateway import Instrument
from hg_live.journal import Journal
from hg_live.providers import Provider
from hg_live.signer import Signer


def main():
    with TemporaryDirectory() as directory:
        journal = Journal(Path(directory) / "check.sqlite", os.environ["HG_ACCOUNT"], "SOL")
        try:
            instrument = Instrument("SOL", 2, 2, 1)  # Illustrative metadata
            with Signer(
                journal, instrument, 10_000_000,
                provider=Provider.env(),
                expected_signer=os.environ["HG_AGENT_ADDRESS"],
                subaccount=False,
            ) as signer:
                print(signer.address)
        finally:
            journal.close()


if __name__ == "__main__":
    main()
```

For an actual rehearsal, use persistent local state and a separate journal for each trading account and market. Set subaccount=True only when the journal address identifies the target subaccount. Direct accounts omit the vault address from the signing envelope. Each signer should be dedicated to one process and journal. The local nonce store does not coordinate different databases or hosts.

## Provider contract

A factory takes zero arguments and returns an object with a public Ethereum address in `address` and a `sign_message(SignableMessage)` method returning an object with a recoverable 65-byte `signature`. Use an installed, operator-controlled module. Never select a factory from market data, account messages or a remote request. Provider code is trusted and is responsible for its own credential handling and logs.

The worker only signs the testnet payload for accepted rehearsal requests. It recovers the signer locally, checks the address and discards the signature. The application receives a digest, nonce, expiry and public signer address. A configured provider that fails never falls back to an ephemeral key. Reopening the same signer preserves nonce history and fences older sessions. Switching identities retires the previous signer in that journal.

See the [venue signing guide](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/signing) and [nonce model](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/nonces-and-api-wallets).
