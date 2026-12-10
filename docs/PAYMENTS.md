# Payments

Nostream can charge an admission fee before it accepts a pubkey's events.
Set `payments.enabled`, choose one processor, and restart the relay.

## Accepting payments

### Before you begin

- Complete the [Production Setup Guide](https://nostream.dev/docs/setup) or the [quick start](../README.md#quick-start-docker-compose)
- Create a `.env` file
- On `.nostr/settings.yaml` file make the following changes:
  - Set `payments.enabled` to `true`
  - Set `payments.feeSchedules.admission[0].enabled` to `true`. The schedules are a list and `[0]` is the entry you edit; the relay charges the sum of every enabled schedule whose pubkey whitelist does not cover the payer, so more than one entry costs more than one fee. The invoice page quotes `[0]` alone (`get-invoice-controller.ts:56`), so with two enabled schedules it shows less than the invoice charges
  - Set `limits.event.pubkey.minBalance` to the minimum balance in msats required to accept events (i.e. `1000000` to require a balance of `1000` sats)

### Choose a processor

Pick one processor from the table below, then:

- Set `payments.processor` in `.nostr/settings.yaml` to its value
- Set its environment variables in your `.env` file and its settings in `.nostr/settings.yaml`. How to get each key and URL is in [Payment processors](../CONFIGURATION.md#payment-processors)
- Restart nostream (`nostream stop` followed by `nostream start`)

The restart uses `nostream stop` and `nostream start`, which is the quick start's CLI. A host deployed with Docker Compose has no such command: recreate the relay instead, with `./deploy/recreate-relay.sh /opt/nostream` from a checkout or the host copy described in [DEPLOY-RUNBOOK.md](DEPLOY-RUNBOOK.md), which also lists the manual equivalent. Run it as the user who ran `deploy/bootstrap.sh`, since that user owns `/opt/nostream/.env` and mode `600` keeps everyone else out. Bootstrap does not install the script, so read that section before relying on it.

| Processor | `payments.processor` | Environment variables | Settings |
| --- | --- | --- | --- |
| [ZEBEDEE](../CONFIGURATION.md#zebedee) | `zebedee` | `ZEBEDEE_API_KEY` | `paymentsProcessors.zebedee.callbackBaseURL` |
| [Nodeless](../CONFIGURATION.md#nodeless) | `nodeless` | `NODELESS_API_KEY`, `NODELESS_WEBHOOK_SECRET` | `paymentsProcessors.nodeless.baseURL`, `paymentsProcessors.nodeless.storeId` |
| [OpenNode](../CONFIGURATION.md#opennode) | `opennode` | `OPENNODE_API_KEY` | `paymentsProcessors.opennode.callbackBaseURL` |
| [LNbits](../CONFIGURATION.md#lnbits) | `lnbits` | `LNBITS_API_KEY` | `paymentsProcessors.lnbits.baseURL`, `paymentsProcessors.lnbits.callbackBaseURL` |
| [LNURL](../CONFIGURATION.md#lnurl) | `lnurl` | — | `paymentsProcessors.lnurl.invoiceURL` |
| [Nostr Wallet Connect (NWC)](../CONFIGURATION.md#nostr-wallet-connect-nwc) | `nwc` | `NWC_URL` | — |

Nodeless is not usable as shipped: its default `paymentsProcessors.nodeless.baseURL`, `https://nodeless.io`, no longer resolves. See [Nodeless](../CONFIGURATION.md#nodeless).

### Verify it works

Ensure payments are required for your public key:

- Visit https://{YOUR-DOMAIN}/
- You should be presented with a form requesting an admission fee to be paid
- Fill out the form and take the necessary steps to pay the invoice
- Wait until the screen indicates that payment was received
- Add your relay URL to your favorite Nostr client (wss://{YOUR-DOMAIN}) and wait for it to connect
- Send a couple notes to test
- Go to https://websocketking.com/ and connect to your relay (wss://{YOUR_DOMAIN})
- Convert your npub to hexadecimal using a [Key Converter](https://damus.io/key/)
- Send the following JSON message: `["REQ", "payment-test", {"authors":["your-pubkey-in-hexadecimal"]}]`
- You should get back the few notes you sent earlier
