import { NextFunction, Request, Response } from 'express'
import { path, pathEq } from 'ramda'
import { createSettings } from '../../factories/settings-factory'
import { escapeHtml } from '../../utils/html'
import { FeeSchedule, PeeringSettings } from '../../@types/settings'
import { DEFAULT_FILTER_LIMIT } from '../../constants/base'
import { fromBech32 } from '../../utils/transform'
import { getTemplate } from '../../utils/template-cache'
import { getPublicPathPrefix, joinPathPrefix } from '../../utils/http'
import { areSubscriptionsEnabled, getSubscriptionPlans } from '../../utils/subscription'
import { isNip77Active } from '../../utils/nip77'
import { isNip86Active } from '../../utils/nip86'
import { resolveRelaySelfPubkey } from '../../utils/nip43'
import packageJson from '../../../package.json'

export const hasExplicitNostrJsonAcceptHeader = (request: Request): boolean => {
  const acceptHeader = request.headers.accept

  if (!acceptHeader) {
    return false
  }

  const acceptHeaderValue = Array.isArray(acceptHeader) ? acceptHeader.join(',') : acceptHeader

  return acceptHeaderValue.split(',').some((token) => {
    const [mediaType, ...params] = token.split(';').map((value) => value.trim().toLowerCase())

    if (mediaType !== 'application/nostr+json') {
      return false
    }

    const quality = params.find((param) => param.startsWith('q='))

    if (!quality) {
      return true
    }

    const qValue = Number.parseFloat(quality.slice(2))

    return !Number.isNaN(qValue) && qValue > 0
  })
}

export const buildPeeringDocument = (peering: PeeringSettings | undefined) => {
  // Disabled peering advertises only the fact that no feeds are offered, so a
  // half-configured section never reads as an offer.
  if (peering?.enabled !== true) {
    return { enabled: false }
  }

  const contact = peering.contact?.trim()
  const endpoint = peering.endpoint?.trim()

  return {
    enabled: true,
    ...(contact ? { contact } : {}),
    ...(endpoint ? { endpoint } : {}),
    // NIP-11 convention: snake_case in the document, and 0/absent both mean
    // no proof-of-work requirement.
    min_pow_difficulty: peering.minRequestPowDifficulty ?? 0,
    ...(peering.ownerAttestation ? { owner_attestation: peering.ownerAttestation } : {}),
    scopes: (peering.scopes ?? []).map((scope) => ({
      kinds: scope.kinds,
      ...(scope.since !== undefined ? { since: scope.since } : {}),
      ...(scope.until !== undefined ? { until: scope.until } : {}),
      ...(scope.windowSeconds !== undefined ? { window_seconds: scope.windowSeconds } : {}),
    })),
    // An empty list is the settlement-free case: terms are expressed as fee
    // entries, so "no fee entry" is meaningful rather than a zero amount.
    terms: (peering.terms ?? []).map(({ amount, unit, period }) => ({ amount, unit, period })),
  }
}

export const rootRequestHandler = (request: Request, response: Response, next: NextFunction) => {
  const settings = createSettings()
  const pathPrefix = getPublicPathPrefix(request, settings)

  if (hasExplicitNostrJsonAcceptHeader(request)) {
    const {
      info: { name, description, banner, icon, pubkey: rawPubkey, contact, relay_url, terms_of_service },
    } = settings

    const paymentsUrl = new URL(relay_url)
    paymentsUrl.protocol = paymentsUrl.protocol === 'wss:' ? 'https:' : 'http:'
    paymentsUrl.pathname = joinPathPrefix(pathPrefix, '/invoices')

    const content = settings.limits?.event?.content
    const eventLimits = settings.limits?.event
    const createdAtLimits = eventLimits?.createdAt
    const hasAdmissionRestriction =
      settings.payments?.enabled === true &&
      Boolean(settings.payments?.feeSchedules?.admission?.some((feeSchedule) => feeSchedule.enabled))
    const subscriptionsEnabled = areSubscriptionsEnabled(settings)
    const hasWriteRestriction =
      hasAdmissionRestriction ||
      // With plans a subscription is what lets a pubkey write, whether or not an admission fee is set.
      subscriptionsEnabled ||
      settings.nip43?.enabled === true ||
      // Publish-only NIP-42 auth is a write condition, not connection-wide auth_required.
      settings.nip42?.authRequired === true ||
      (eventLimits?.eventId?.minLeadingZeroBits ?? 0) > 0 ||
      (eventLimits?.pubkey?.minLeadingZeroBits ?? 0) > 0 ||
      eventLimits?.pow?.enabled === true ||
      (eventLimits?.pubkey?.whitelist?.length ?? 0) > 0 ||
      (eventLimits?.pubkey?.blacklist?.length ?? 0) > 0 ||
      (eventLimits?.kind?.whitelist?.length ?? 0) > 0 ||
      (eventLimits?.kind?.blacklist?.length ?? 0) > 0

    const pubkey = rawPubkey.startsWith('npub1') ? fromBech32(rawPubkey) : rawPubkey
    // NIP-43 clients verify relay-signed events against `self`, so it must be the
    // key the relay actually signs with. `info.self` is only authoritative when it
    // parses; otherwise (unset, or still the placeholder) we advertise the derived
    // signing pubkey, which is correct by construction.
    const self = resolveRelaySelfPubkey(settings)

    const relayInformationDocument = {
      name,
      description,
      ...(banner !== undefined ? { banner } : {}),
      ...(icon !== undefined ? { icon } : {}),
      pubkey,
      ...(self !== undefined ? { self } : {}),
      contact,
      // NIP-43: clients MUST only send join requests to relays advertising 43,
      // so only advertise it when the feature is actually enabled. Likewise 77
      // only while this relay answers NEG-OPEN itself (enabled, PostgreSQL backend). 86 only while someone can
      // actually use the management API.
      supported_nips: packageJson.supportedNips.filter(
        (nip: number) =>
          (nip !== 43 || settings.nip43?.enabled === true) &&
          (nip !== 77 || isNip77Active(settings)) &&
          (nip !== 86 || isNip86Active(settings)),
      ),
      supported_nip_extensions: packageJson.supportedNipExtensions,
      supported_mips: packageJson.supportedMips,
      software: packageJson.repository.url,
      version: packageJson.version,
      ...(terms_of_service !== undefined ? { terms_of_service } : {}),
      limitation: {
        max_message_length: settings.network.maxPayloadSize,
        max_subscriptions: settings.limits?.client?.subscription?.maxSubscriptions,
        max_filters: settings.limits?.client?.subscription?.maxFilters,
        // NIP-11 has no field for the number of values a client may put in a
        // filter's array criteria (ids, authors, kinds, #<tag>), so the limit
        // the relay enforces is advertised as a non-standard extension.
        max_filter_values: settings.limits?.client?.subscription?.maxFilterValues,
        max_limit: settings.limits?.client?.subscription?.maxLimit,
        max_subid_length: settings.limits?.client?.subscription?.maxSubscriptionIdLength,
        min_prefix: settings.limits?.client?.subscription?.minPrefixLength,
        max_event_tags: 2500,
        max_content_length: Array.isArray(content)
          ? content[0].maxLength // best guess since we have per-kind limits
          : content?.maxLength,
        // When adaptive PoW is enabled it replaces the static minLeadingZeroBits checks
        // entirely. Advertise the lowest difficulty any client may be accepted at:
        // - Without WoT thresholds: floorBits is the guaranteed minimum.
        // - With WoT thresholds: a trusted pubkey may receive a further reduction down
        //   to ceil(floorBits * minFactor) where minFactor is the smallest configured
        //   difficultyFactor. Advertising floorBits when trusted pubkeys may be accepted
        //   at lower difficulty would mislead clients (NIP-11 contract violation).
        min_pow_difficulty: eventLimits?.pow?.enabled
          ? (() => {
              const thresholds = eventLimits.pow.wotThresholds
              if (thresholds?.length) {
                const minFactor = Math.min(...thresholds.map((t) => t.difficultyFactor))
                return Math.ceil(eventLimits.pow.floorBits * minFactor)
              }
              return eventLimits.pow.floorBits
            })()
          : eventLimits?.eventId?.minLeadingZeroBits,
        // NIP-11: auth_required means AUTH before any action. We only gate publishes
        // via nip42.authRequired (advertised as restricted_writes instead).
        auth_required: false,
        payment_required: settings.payments?.enabled,
        created_at_lower_limit: createdAtLimits?.maxNegativeDelta,
        created_at_upper_limit: createdAtLimits?.maxPositiveDelta,
        default_limit: DEFAULT_FILTER_LIMIT,
        restricted_writes: hasWriteRestriction,
        search_supported: settings.nip50?.enabled ?? false,
      },
      payments_url: paymentsUrl.toString(),
      fees: {
        ...(settings.payments
          ? Object.getOwnPropertyNames(settings.payments.feeSchedules).reduce(
              (prev, feeName) => {
                const feeSchedules = settings.payments.feeSchedules[feeName] as FeeSchedule[]

                return {
                  ...prev,
                  [feeName]: feeSchedules.reduce(
                    (fees, fee) => (fee.enabled ? [...fees, { amount: fee.amount, unit: 'msats' }] : fees),
                    [],
                  ),
                }
              },
              {} as Record<string, { amount: number | bigint; unit: string }[]>,
            )
          : {}),
        // NIP-11 `fees.subscription`: one entry per plan, `period` in seconds. `id` is what a client sends as
        // `planId` to `POST /invoices`; clients that do not know it ignore it.
        ...(subscriptionsEnabled
          ? {
              subscription: getSubscriptionPlans(settings).map((plan) => ({
                id: plan.id,
                amount: Number(plan.amount),
                unit: 'msats',
                period: plan.intervalSeconds,
                ...(plan.description ? { description: plan.description } : {}),
              })),
            }
          : {}),
      },
      peering: buildPeeringDocument(settings.peering),
    }

    response
      .setHeader('content-type', 'application/nostr+json')
      .setHeader('access-control-allow-origin', '*')
      .setHeader('access-control-allow-headers', '*')
      .setHeader('access-control-allow-methods', 'GET, OPTIONS')
      .status(200)
      .send(relayInformationDocument)

    return
  }

  const admissionFeeEnabled =
    pathEq(['payments', 'enabled'], true, settings) &&
    pathEq(['payments', 'feeSchedules', 'admission', '0', 'enabled'], true, settings)
  const admissionFee = path<FeeSchedule>(['payments', 'feeSchedules', 'admission', '0'], settings)
  const amount = admissionFeeEnabled && admissionFee ? (BigInt(admissionFee.amount) / 1000n).toString() : '0'

  let page: string
  try {
    page = getTemplate('./resources/index.html')
      .replaceAll('{{name}}', escapeHtml(settings.info.name))
      .replaceAll('{{description}}', escapeHtml(settings.info.description ?? ''))
      .replaceAll('{{relay_url}}', escapeHtml(settings.info.relay_url))
      .replaceAll('{{amount}}', amount)
      .replaceAll('{{path_prefix}}', escapeHtml(pathPrefix))
      .replaceAll('{{payments_section_class}}', admissionFeeEnabled ? '' : 'd-none')
      .replaceAll('{{no_payments_section_class}}', admissionFeeEnabled ? 'd-none' : '')
      .replaceAll('{{nonce}}', response.locals.nonce)
  } catch (err) {
    next(err)
    return
  }

  response.status(200).setHeader('content-type', 'text/html; charset=utf8').send(page)
}
