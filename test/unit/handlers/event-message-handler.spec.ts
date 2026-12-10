import EventEmitter from 'events'

import Sinon, { SinonFakeTimers, SinonStub } from 'sinon'
import chai from 'chai'
import chaiAsPromised from 'chai-as-promised'
import sinonChai from 'sinon-chai'

chai.use(sinonChai)
chai.use(chaiAsPromised)

import { EventLimits, Settings } from '../../../src/@types/settings'
import { identifyEvent, signEvent } from '../../../src/utils/event'
import { IncomingEventMessage, MessageType } from '../../../src/@types/messages'
import { CacheAdmissionState } from '../../../src/constants/caching'
import { Event } from '../../../src/@types/event'
import { EventKinds, EventExpirationTimeMetadataKey, EventTags } from '../../../src/constants/base'
import { EventMessageHandler } from '../../../src/handlers/event-message-handler'
import { IUserRepository } from '../../../src/@types/repositories'
import { IWebSocketAdapter } from '../../../src/@types/adapters'
import { SubscriptionStatus, UserSubscription } from '../../../src/@types/user-subscription'
import { getCurrentRate, recordEvent, resetAdaptivePowState } from '../../../src/utils/adaptive-pow'
import { WebSocketAdapterEvent } from '../../../src/constants/adapter'

import * as nip05Utils from '../../../src/utils/nip05'

const { expect } = chai

describe('EventMessageHandler', () => {
  let webSocket: IWebSocketAdapter
  let handler: EventMessageHandler
  let userRepository: IUserRepository
  let eventRepository: any
  let event: Event
  let message: IncomingEventMessage
  let sandbox: Sinon.SinonSandbox
  let origEnv: NodeJS.ProcessEnv

  let originalConsoleWarn: (message?: any, ...optionalParams: any[]) => void | undefined = undefined

  beforeEach(() => {
    sandbox = Sinon.createSandbox()
    origEnv = { ...process.env }
    process.env = {
      // deepcode ignore HardcodedNonCryptoSecret/test: <please specify a reason of ignoring this>
      SECRET: 'changeme',
    }
    originalConsoleWarn = console.warn
    console.warn = () => undefined
    event = {
      content: 'hello',
      created_at: 1665546189,
      id: 'f'.repeat(64),
      kind: 1,
      pubkey: 'f'.repeat(64),
      sig: 'f'.repeat(128),
      tags: [],
    }
    userRepository = {
      isVanished: async () => false,
    } as any
  })

  afterEach(() => {
    process.env = origEnv
    console.warn = originalConsoleWarn
    sandbox.restore()
  })

  describe('handleMessage', () => {
    let canAcceptEventStub: Sinon.SinonStub
    let isEventValidStub: Sinon.SinonStub
    let strategyFactoryStub: Sinon.SinonStub
    let onMessageSpy: Sinon.SinonSpy
    let strategyExecuteStub: Sinon.SinonStub
    let isRateLimitedStub: Sinon.SinonStub
    let isUserAdmitted: Sinon.SinonStub

    beforeEach(() => {
      resetAdaptivePowState()
      canAcceptEventStub = sandbox.stub(EventMessageHandler.prototype, 'canAcceptEvent' as any)
      isEventValidStub = sandbox.stub(EventMessageHandler.prototype, 'isEventValid' as any)
      isUserAdmitted = sandbox.stub(EventMessageHandler.prototype, 'isUserAdmitted' as any)
      eventRepository = { isEventBanned: sandbox.stub().resolves(false) } as any
      userRepository = {
        isVanished: sandbox.stub().resolves(false),
      } as any
      strategyExecuteStub = sandbox.stub()
      strategyFactoryStub = sandbox.stub().returns({
        execute: strategyExecuteStub,
      })
      onMessageSpy = sandbox.fake.returns(undefined)
      webSocket = new EventEmitter() as any
      webSocket.on(WebSocketAdapterEvent.Message, onMessageSpy)
      message = [MessageType.EVENT, event]
      isRateLimitedStub = sandbox.stub(EventMessageHandler.prototype, 'isRateLimited' as any).resolves({ status: 'allowed' })
      handler = new EventMessageHandler(
        webSocket as any,
        strategyFactoryStub,
        eventRepository,
        userRepository,
        () =>
          ({
            info: { relay_url: 'relay_url' },
          }) as any,
        {} as any,
        { hasKey: async () => false, setKey: async () => true } as any,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )
    })

    afterEach(() => {
      isEventValidStub.restore()
      canAcceptEventStub.restore()
      webSocket.removeAllListeners()
    })

    it("rejects event if it can't be accepted", async () => {
      canAcceptEventStub.returns('reason')

      await handler.handleMessage(message)

      expect(canAcceptEventStub).to.have.been.calledOnceWithExactly(event)
      expect(onMessageSpy).to.have.been.calledOnceWithExactly([MessageType.OK, event.id, false, 'reason'])
      expect(strategyFactoryStub).not.to.have.been.called
    })

    it('rejects event if rate-limited with the backoff in ms', async () => {
      isRateLimitedStub.resolves({ status: 'limited', retryAfterMs: 60000 })

      await handler.handleMessage(message)

      expect(isRateLimitedStub).to.have.been.calledOnceWithExactly(event)
      expect(onMessageSpy).to.have.been.calledOnceWithExactly([
        MessageType.OK,
        event.id,
        false,
        'rate-limited: slow down',
        '60000',
      ])
      expect(strategyFactoryStub).not.to.have.been.called
    })

    // A limiter outage is our fault. Announcing `rate-limited` made every
    // connected client back off for it, so the refusal names the error instead.
    it('rejects event with an error, not a backoff, when the limiter is unavailable', async () => {
      isRateLimitedStub.resolves({ status: 'unavailable' })

      await handler.handleMessage(message)

      expect(onMessageSpy).to.have.been.calledOnceWithExactly([
        MessageType.OK,
        event.id,
        false,
        'error: rate limiter unavailable',
      ])
      expect(strategyFactoryStub).not.to.have.been.called
    })

    it('rejects event if request to vanish is active for pubkey', async () => {
      canAcceptEventStub.returns(undefined)
      isEventValidStub.resolves(undefined)
      ;(userRepository.isVanished as any).resolves(true)

      await handler.handleMessage(message)

      expect(userRepository.isVanished as any).to.have.been.calledOnceWithExactly(event.pubkey)
      expect(onMessageSpy).to.have.been.calledOnceWithExactly([
        MessageType.OK,
        event.id,
        false,
        'blocked: request to vanish active for pubkey',
      ])
      expect(strategyFactoryStub).not.to.have.been.called
    })

    it('rejects event if invalid', async () => {
      isEventValidStub.resolves('reason')

      await handler.handleMessage(message)

      expect(isEventValidStub).to.have.been.calledOnceWithExactly(event)
      expect(onMessageSpy).not.to.have.been.calledOnceWithExactly()
      expect(strategyFactoryStub).not.to.have.been.called
    })

    it('rejects event if user is not admitted', async () => {
      isUserAdmitted.resolves('reason')

      await handler.handleMessage(message)

      expect(isUserAdmitted).to.have.been.calledWithExactly(event)
      expect(strategyFactoryStub).not.to.have.been.called
    })

    it('rejects event if NIP-05 verification is required', async () => {
      canAcceptEventStub.returns(undefined)
      isEventValidStub.resolves(undefined)
      isUserAdmitted.resolves(undefined)
      sandbox.stub(EventMessageHandler.prototype, 'checkNip05Verification' as any).resolves('blocked: NIP-05 verification required')

      await handler.handleMessage(message)

      expect(onMessageSpy).to.have.been.calledOnceWithExactly([
        MessageType.OK,
        event.id,
        false,
        'blocked: NIP-05 verification required',
      ])
      expect(strategyFactoryStub).not.to.have.been.called
    })

    it('rejects event if it is expired', async () => {
      isEventValidStub.resolves(undefined)

      const expiredEvent = {
        ...event,
        tags: [['expiration', '1600000']],
      }

      const expiredEventMessage: any = [MessageType.EVENT, expiredEvent]

      await handler.handleMessage(expiredEventMessage)

      expect(isEventValidStub).to.have.been.calledOnceWithExactly(expiredEvent)

      expect(onMessageSpy).to.have.been.calledOnceWithExactly([MessageType.OK, event.id, false, 'event is expired'])
      expect(strategyExecuteStub).not.to.have.been.called
    })

    it('does not call strategy if none given', async () => {
      isEventValidStub.returns(undefined)
      canAcceptEventStub.returns(undefined)
      strategyFactoryStub.returns(undefined)

      await handler.handleMessage(message)

      expect(isEventValidStub).to.have.been.calledOnceWithExactly(event)
      expect(onMessageSpy).not.to.have.been.calledOnceWithExactly()
      expect(strategyFactoryStub).to.have.been.calledOnceWithExactly([event, webSocket])
      expect(strategyExecuteStub).not.to.have.been.called
    })

    it('rejects a banned event without creating the strategy', async () => {
      isEventValidStub.returns(undefined)
      canAcceptEventStub.returns(undefined)
      eventRepository.isEventBanned.resolves(true)

      await handler.handleMessage(message)

      expect(onMessageSpy).to.have.been.calledOnceWithExactly([
        MessageType.OK,
        event.id,
        false,
        'blocked: this event has been banned by the relay',
      ])
      expect(strategyFactoryStub).not.to.have.been.called
    })

    it('does not store the event when it cannot be checked against the bans', async () => {
      isEventValidStub.returns(undefined)
      canAcceptEventStub.returns(undefined)
      eventRepository.isEventBanned.rejects(new Error('database is down'))

      await handler.handleMessage(message)

      expect(onMessageSpy).to.have.been.calledOnceWithExactly([
        MessageType.OK,
        event.id,
        false,
        'error: unable to process event',
      ])
      expect(strategyFactoryStub).not.to.have.been.called
    })

    it('calls strategy with event', async () => {
      isEventValidStub.returns(undefined)
      canAcceptEventStub.returns(undefined)

      await handler.handleMessage(message)

      expect(isEventValidStub).to.have.been.calledOnceWithExactly(event)
      expect(onMessageSpy).not.to.have.been.calledOnceWithExactly()
      expect(strategyFactoryStub).to.have.been.calledOnceWithExactly([event, webSocket])
      expect(strategyExecuteStub).to.have.been.calledOnceWithExactly(event)
    })

    it('hands the event to the NIP-05 handling after the strategy has run', async () => {
      isEventValidStub.returns(undefined)
      canAcceptEventStub.returns(undefined)
      const nip05Stub = sandbox.stub(EventMessageHandler.prototype, 'processNip05MetadataIfCurrent' as any).resolves()

      await handler.handleMessage(message)

      expect(nip05Stub).to.have.been.calledOnceWithExactly(event)
      expect(nip05Stub).to.have.been.calledAfter(strategyExecuteStub)
    })

    it('does not run the NIP-05 handling when the strategy rejects', async () => {
      isEventValidStub.returns(undefined)
      canAcceptEventStub.returns(undefined)
      strategyExecuteStub.rejects()
      const nip05Stub = sandbox.stub(EventMessageHandler.prototype, 'processNip05MetadataIfCurrent' as any).resolves()

      await handler.handleMessage(message)

      expect(nip05Stub).not.to.have.been.called
    })

    it('does not reject if strategy rejects', async () => {
      isEventValidStub.returns(undefined)
      canAcceptEventStub.returns(undefined)

      strategyExecuteStub.rejects()

      return expect(handler.handleMessage(message)).to.eventually.be.fulfilled
    })

    describe('adaptive pow load recording', () => {
      const powSettings = () =>
        ({
          info: { relay_url: 'relay_url' },
          limits: {
            event: {
              pow: { enabled: true, floorBits: 8, ceilingBits: 24, targetEventsPerSecond: 10, periodMs: 60000 },
            },
          },
        }) as any

      it('does not record load for an event rejected before acceptance (canAcceptEvent)', async () => {
        const powHandler = new EventMessageHandler(
          webSocket as any,
          strategyFactoryStub,
          eventRepository,
          userRepository,
          powSettings,
          {} as any,
          { hasKey: async () => false, setKey: async () => true } as any,
          () => ({ hit: async () => ({ limited: false }) }),
          {} as any,
        )
        canAcceptEventStub.returns('rejected: pow')

        await powHandler.handleMessage(message)

        expect(getCurrentRate()).to.equal(0)
      })

      it('does not record load for an event rejected by rate limiting', async () => {
        const powHandler = new EventMessageHandler(
          webSocket as any,
          strategyFactoryStub,
          eventRepository,
          userRepository,
          powSettings,
          {} as any,
          { hasKey: async () => false, setKey: async () => true } as any,
          () => ({ hit: async () => ({ limited: false }) }),
          {} as any,
        )
        isRateLimitedStub.resolves({ status: 'limited', retryAfterMs: 60000 })

        await powHandler.handleMessage(message)

        expect(getCurrentRate()).to.equal(0)
      })

      it('records load only once the event clears every check and is dispatched', async () => {
        const powHandler = new EventMessageHandler(
          webSocket as any,
          strategyFactoryStub,
          eventRepository,
          userRepository,
          powSettings,
          {} as any,
          { hasKey: async () => false, setKey: async () => true } as any,
          () => ({ hit: async () => ({ limited: false }) }),
          {} as any,
        )
        isEventValidStub.returns(undefined)
        canAcceptEventStub.returns(undefined)

        await powHandler.handleMessage(message)

        expect(getCurrentRate()).to.be.greaterThan(0)
        expect(strategyExecuteStub).to.have.been.calledOnceWithExactly(event)
      })
    })
  })

  describe('canAcceptEvent', () => {
    let eventLimits: EventLimits
    let settings: Settings
    let clock: SinonFakeTimers

    beforeEach(() => {
      clock = Sinon.useFakeTimers(1665546189000)

      eventLimits = {
        createdAt: {
          maxNegativeDelta: 100000,
          maxPositiveDelta: 100000,
        },
        eventId: {
          minLeadingZeroBits: 0,
        },
        kind: {
          blacklist: [],
          whitelist: [],
        },
        pubkey: {
          minBalance: 0n,
          minLeadingZeroBits: 0,
          blacklist: [],
          whitelist: [],
        },
        content: {
          maxLength: 0,
        },
      }
      settings = {
        info: {
          relay_url: 'relay_url',
        },
        limits: {
          event: eventLimits,
        },
      } as any
      handler = new EventMessageHandler(
        {} as any,
        () => null,
        {} as any,
        userRepository,
        () => settings,
        {} as any,
        { hasKey: async () => false, setKey: async () => true } as any,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )
    })

    afterEach(() => {
      clock.restore()
    })

    describe('createdAt', () => {
      it('returns undefined if event pubkey equals relay public key', async () => {
        sandbox.stub(EventMessageHandler.prototype, 'getRelayPublicKey' as any).returns(event.pubkey)
        eventLimits.createdAt.maxPositiveDelta = 1
        event.created_at += 999

        expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
      })

      describe('maxPositiveDelta', () => {
        it('returns undefined if maxPositiveDelta is zero', async () => {
          eventLimits.createdAt.maxPositiveDelta = 0

          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns reason if createdDate is too far in the future', async () => {
          eventLimits.createdAt.maxPositiveDelta = 100
          event.created_at += 101

          expect(
            await (handler as any).canAcceptEvent(event)
          ).to.equal('rejected: created_at is more than 100 seconds in the future')
        })
      })

      describe('maxNegativeDelta', () => {
        it('returns undefined if maxNegativeDelta is zero', async () => {
          eventLimits.createdAt.maxNegativeDelta = 0

          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns reason if createdDate is too far in the past', async () => {
          eventLimits.createdAt.maxNegativeDelta = 100
          event.created_at -= 101

          expect(await (handler as any).canAcceptEvent(event)).to.equal(
            'rejected: created_at is more than 100 seconds in the past',
          )
        })
      })
    })

    describe('content', () => {
      describe('maxLength', () => {
        it('returns undefined if maxLength is disabled', async () => {
          eventLimits.content = [{ maxLength: 0 }]

          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns undefned if content is not too long', async () => {
          eventLimits.content = [{ maxLength: 1 }]
          event.content = 'x'.repeat(1)

          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns undefined if kind does not match', async () => {
          eventLimits.content = [{ kinds: [EventKinds.SET_METADATA], maxLength: 1 }]
          event.content = 'x'

          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns undefined if kind matches but content is short', async () => {
          eventLimits.content = [{ kinds: [EventKinds.TEXT_NOTE], maxLength: 1 }]
          event.content = 'x'

          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns reason if kind matches but content is too long', async () => {
          eventLimits.content = [{ kinds: [EventKinds.TEXT_NOTE], maxLength: 1 }]
          event.content = 'xx'

          expect(await (handler as any).canAcceptEvent(event)).to.equal('rejected: content is longer than 1 bytes')
        })

        it('returns reason if content is too long', async () => {
          eventLimits.content = [{ maxLength: 1 }]
          event.content = 'x'.repeat(2)

          expect(await (handler as any).canAcceptEvent(event)).to.equal('rejected: content is longer than 1 bytes')
        })
      })

      describe('maxLength (deprecated)', () => {
        it('returns undefined if maxLength is zero', async () => {
          eventLimits.content = { maxLength: 0 }

          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns undefined if content is short', async () => {
          eventLimits.content = { maxLength: 100 }
          event.content = 'x'.repeat(100)

          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns reason if content is too long', async () => {
          eventLimits.content = { maxLength: 1 }
          event.content = 'xx'

          expect(await (handler as any).canAcceptEvent(event)).to.equal('rejected: content is longer than 1 bytes')
        })

        it('returns undefined if kind matches and content is short', async () => {
          eventLimits.content = { kinds: [EventKinds.TEXT_NOTE], maxLength: 1 }
          event.content = 'x'

          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns undefined if kind does not match and content is too long', async () => {
          eventLimits.content = { kinds: [EventKinds.SET_METADATA], maxLength: 1 }
          event.content = 'xx'

          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns reason if content is too long', async () => {
          eventLimits.content = { maxLength: 1 }
          event.content = 'xx'

          expect(await (handler as any).canAcceptEvent(event)).to.equal('rejected: content is longer than 1 bytes')
        })

        it('returns undefined if content is not set', async () => {
          eventLimits.content = undefined
          event.content = 'xx'

          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })
      })

      describe('maxNegativeDelta', () => {
        it('returns undefined if maxNegativeDelta is zero', async () => {
          eventLimits.createdAt.maxNegativeDelta = 0

          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns reason if createdDate is too far in the past', async () => {
          eventLimits.createdAt.maxNegativeDelta = 100
          event.created_at -= 101

          expect(await (handler as any).canAcceptEvent(event)).to.equal(
            'rejected: created_at is more than 100 seconds in the past',
          )
        })
      })
    })

    describe('eventId', () => {
      describe('minLeadingZeroBits', () => {
        it('returns undefined if minLeadingZeroBits is zero', async () => {
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns undefined if eventId has sufficient proof of work ', async () => {
          eventLimits.eventId.minLeadingZeroBits = 15
          event.id = '0001' + 'f'.repeat(60)
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns reason if eventId has insufficient proof of work ', async () => {
          eventLimits.eventId.minLeadingZeroBits = 16
          event.id = '00' + 'f'.repeat(62)
          expect(await (handler as any).canAcceptEvent(event)).to.equal('pow: difficulty 8<16')
        })
      })
    })

    describe('pubkey', () => {
      describe('minLeadingZeroBits', () => {
        it('returns undefined if minLeadingZeroBits is zero', async () => {
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns undefined if pubkey has sufficient proof of work ', async () => {
          eventLimits.pubkey.minLeadingZeroBits = 17
          event.pubkey = '00007' + 'f'.repeat(59)
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns reason if pubkey has insufficient proof of work ', async () => {
          eventLimits.pubkey.minLeadingZeroBits = 16
          event.pubkey = '0'.repeat(2) + 'f'.repeat(62)
          expect(await (handler as any).canAcceptEvent(event)).to.equal('pow: pubkey difficulty 8<16')
        })
      })

      describe('pow (adaptive)', () => {
        beforeEach(() => {
          resetAdaptivePowState()
        })

        it('uses the floor difficulty while the observed rate is at or under target', async () => {
          eventLimits.pow = {
            enabled: true,
            floorBits: 8,
            ceilingBits: 24,
            targetEventsPerSecond: 100,
            periodMs: 60000,
          }
          event.id = '00' + 'f'.repeat(62) // 8 leading zero bits
          event.pubkey = '00001' + 'f'.repeat(59) // irrelevant here: pubkey.minLeadingZeroBits is unset

          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('rejects with the floor difficulty when insufficient and under target', async () => {
          eventLimits.pow = {
            enabled: true,
            floorBits: 9,
            ceilingBits: 24,
            targetEventsPerSecond: 100,
            periodMs: 60000,
          }
          event.id = '00' + 'f'.repeat(62) // 8 leading zero bits

          expect(await (handler as any).canAcceptEvent(event)).to.equal('pow: difficulty 8<9')
        })

        it('does not apply the adaptive difficulty to the pubkey check', async () => {
          eventLimits.pow = {
            enabled: true,
            floorBits: 9,
            ceilingBits: 24,
            targetEventsPerSecond: 100,
            periodMs: 60000,
          }
          event.id = '0001' + 'f'.repeat(60) // sufficient eventId pow
          event.pubkey = '00' + 'f'.repeat(62) // 8 leading zero bits -- below the adaptive floor of 9

          // pubkey.minLeadingZeroBits is unset (0/disabled), so this must pass:
          // adaptive PoW never gates the pubkey axis, only eventId.
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('still enforces the static pubkey.minLeadingZeroBits setting while adaptive pow is enabled', async () => {
          eventLimits.pubkey.minLeadingZeroBits = 16
          eventLimits.pow = {
            enabled: true,
            floorBits: 0,
            ceilingBits: 24,
            targetEventsPerSecond: 100,
            periodMs: 60000,
          }
          event.id = '0001' + 'f'.repeat(60) // sufficient eventId pow (floor is 0 anyway)
          event.pubkey = '00' + 'f'.repeat(62) // 8 leading zero bits, insufficient against the static 16

          expect(await (handler as any).canAcceptEvent(event)).to.equal('pow: pubkey difficulty 8<16')
        })

        it('scales the required difficulty up as the sustained recorded rate exceeds target', async () => {
          eventLimits.pow = {
            enabled: true,
            floorBits: 8,
            ceilingBits: 24,
            targetEventsPerSecond: 2,
            periodMs: 60000,
          }
          event.id = '00' + 'f'.repeat(62) // 8 leading zero bits, passes only the floor
          event.pubkey = '00001' + 'f'.repeat(59) // irrelevant here: pubkey.minLeadingZeroBits is unset

          // canAcceptEvent only reads the current difficulty -- it no longer records
          // load itself (that now happens in handleMessage, after full acceptance).
          // Simulate a real sustained rate of 2.6 events/sec (1.3x the 2/s target,
          // deliberately not 1.5x -- that ratio sits exactly on ceil()'s integer
          // boundary, which the EWMA's convergence can overshoot by a hair) by
          // driving recordEvent() with time-spaced calls until the EWMA converges.
          const periodMs = 60000
          const intervalMs = 1000 / 2.6
          let now = 1000
          for (let i = 0; i < Math.ceil((periodMs * 20) / intervalMs); i++) {
            recordEvent(periodMs, now)
            now += intervalMs
          }

          expect(await (handler as any).canAcceptEvent(event)).to.equal('pow: difficulty 8<13') // ratio=1.3 -> 8+ceil(0.3*16)=13
        })

        it('does not record load itself -- repeated calls do not change the observed rate', async () => {
          eventLimits.pow = {
            enabled: true,
            floorBits: 8,
            ceilingBits: 24,
            targetEventsPerSecond: 100,
            periodMs: 60000,
          }
          event.id = '00' + 'f'.repeat(62) // 8 leading zero bits
          event.pubkey = '00001' + 'f'.repeat(59) // irrelevant here: pubkey.minLeadingZeroBits is unset

          await (handler as any).canAcceptEvent(event)
          await (handler as any).canAcceptEvent(event)
          await (handler as any).canAcceptEvent(event)

          expect(getCurrentRate()).to.equal(0)
        })

        it('ignores the static eventId.minLeadingZeroBits setting while adaptive pow is enabled', async () => {
          eventLimits.eventId.minLeadingZeroBits = 40
          eventLimits.pow = {
            enabled: true,
            floorBits: 0,
            ceilingBits: 24,
            targetEventsPerSecond: 100,
            periodMs: 60000,
          }

          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        describe('wotThresholds', () => {
          let getDistanceStub: Sinon.SinonStub
          let wotHandler: EventMessageHandler

          beforeEach(() => {
            getDistanceStub = Sinon.stub()
            wotHandler = new EventMessageHandler(
              {} as any,
              () => null,
              {} as any,
              userRepository,
              () => settings,
              {} as any,
              { hasKey: async () => false, setKey: async () => true } as any,
              () => ({ hit: async () => ({ limited: false }) }),
              { getDistance: getDistanceStub } as any,
            )

            eventLimits.pow = {
              enabled: true,
              floorBits: 16,
              ceilingBits: 24,
              targetEventsPerSecond: 100,
              periodMs: 60000,
              wotThresholds: [
                { maxDistance: 1, difficultyFactor: 0 },
                { maxDistance: 2, difficultyFactor: 0.5 },
              ],
            }
            event.id = 'f'.repeat(64) // 0 leading zero bits -- fails any non-zero requirement
          })

          it('does not consult the WoT graph when no thresholds are configured', async () => {
            eventLimits.pow!.wotThresholds = undefined

            await (wotHandler as any).canAcceptEvent(event)

            expect(getDistanceStub).not.to.have.been.called
          })

          it('bypasses eventId PoW entirely for a direct follow (distance 1)', async () => {
            getDistanceStub.resolves(1)

            expect(await (wotHandler as any).canAcceptEvent(event)).to.be.undefined
          })

          it('applies a partial reduction at distance 2 (half of the floor of 16 is 8)', async () => {
            getDistanceStub.resolves(2)
            event.id = '00' + 'f'.repeat(62) // 8 leading zero bits -- meets the reduced requirement exactly

            expect(await (wotHandler as any).canAcceptEvent(event)).to.be.undefined
          })

          it('rejects at distance 2 when the event does not meet even the reduced requirement', async () => {
            getDistanceStub.resolves(2)
            event.id = '0' + 'f'.repeat(63) // 4 leading zero bits -- below the reduced requirement of 8

            expect(await (wotHandler as any).canAcceptEvent(event)).to.equal('pow: difficulty 4<8')
          })

          it('requires the full computed difficulty for a pubkey outside the trust graph', async () => {
            getDistanceStub.resolves(undefined)

            expect(await (wotHandler as any).canAcceptEvent(event)).to.equal('pow: difficulty 0<16')
          })

          it('requires the full computed difficulty beyond every threshold', async () => {
            getDistanceStub.resolves(5)

            expect(await (wotHandler as any).canAcceptEvent(event)).to.equal('pow: difficulty 0<16')
          })
        })
      })

      describe('blacklist', () => {
        it('returns undefined if blacklist is empty', async () => {
          eventLimits.pubkey.blacklist = []
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns undefined if pubkey is not blacklisted', async () => {
          eventLimits.pubkey.blacklist = ['aabbcc']
          event.pubkey = 'fffff'
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns undefined if pubkey is not an exact match in the blacklist', async () => {
          eventLimits.pubkey.blacklist = ['aa55']
          event.pubkey = 'aabbcc'
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns reason if pubkey is blacklisted', async () => {
          eventLimits.pubkey.blacklist = ['aabbcc']
          event.pubkey = 'aabbcc'
          expect(await (handler as any).canAcceptEvent(event)).to.equal('blocked: pubkey not allowed')
        })

        it('returns undefined if pubkey extends a blacklist entry but is not an exact match', async () => {
          eventLimits.pubkey.blacklist = ['aa55']
          event.pubkey = 'aa55ccddeeff'
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })
      })

      describe('whitelist', () => {
        it('returns undefined if whitelist is empty', async () => {
          eventLimits.pubkey.whitelist = []
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns undefined if pubkey is whitelisted', async () => {
          eventLimits.pubkey.whitelist = ['aabbcc']
          event.pubkey = 'aabbcc'
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns reason if pubkey is not an exact match in the whitelist', async () => {
          eventLimits.pubkey.whitelist = ['aa55']
          event.pubkey = 'aa55ccddeeff'
          expect(await (handler as any).canAcceptEvent(event)).to.equal('blocked: pubkey not allowed')
        })

        it('returns reason if pubkey is not whitelisted', async () => {
          eventLimits.pubkey.whitelist = ['ffffff']
          event.pubkey = 'aabbcc'
          expect(await (handler as any).canAcceptEvent(event)).to.equal('blocked: pubkey not allowed')
        })

        it('returns reason if pubkey is not whitelisted by exact match', async () => {
          eventLimits.pubkey.whitelist = ['aa55']
          event.pubkey = 'aabbccddeeff'
          expect(await (handler as any).canAcceptEvent(event)).to.equal('blocked: pubkey not allowed')
        })
      })
    })

    describe('kind', () => {
      describe('blacklist', () => {
        it('returns undefined if blacklist is empty', async () => {
          eventLimits.kind.blacklist = []
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns undefined if kind is not blacklisted', async () => {
          eventLimits.kind.blacklist = [5]
          event.kind = 4
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns undefined if kind is not blacklisted in range', async () => {
          eventLimits.kind.blacklist = [[1, 5]]
          event.kind = EventKinds.REACTION
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns reason if kind is blacklisted in range', async () => {
          eventLimits.kind.blacklist = [[1, 5]]
          event.kind = 4
          expect(await (handler as any).canAcceptEvent(event)).to.equal('blocked: event kind 4 not allowed')
        })
      })

      describe('whitelist', () => {
        it('returns undefined if whitelist is empty', async () => {
          eventLimits.kind.whitelist = []
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns undefined if kind is whitelisted', async () => {
          eventLimits.kind.whitelist = [5]
          event.kind = 5
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns undefined if kind is whitelisted in range', async () => {
          eventLimits.kind.whitelist = [[1, 5]]
          event.kind = 3
          expect(await (handler as any).canAcceptEvent(event)).to.be.undefined
        })

        it('returns reason if kind is blacklisted and whitelisted in range', async () => {
          eventLimits.kind.blacklist = [3]
          eventLimits.kind.whitelist = [[1, 5]]
          event.kind = 3
          expect(await (handler as any).canAcceptEvent(event)).to.equal('blocked: event kind 3 not allowed')
        })

        it('returns reason if kind is blacklisted and whitelisted', async () => {
          eventLimits.kind.blacklist = [3]
          eventLimits.kind.whitelist = [3]
          event.kind = 3
          expect(await (handler as any).canAcceptEvent(event)).to.equal('blocked: event kind 3 not allowed')
        })

        it('returns reason if kind is not whitelisted', async () => {
          eventLimits.kind.whitelist = [5]
          event.kind = 4
          expect(await (handler as any).canAcceptEvent(event)).to.equal('blocked: event kind 4 not allowed')
        })

        it('returns reason if kind is not whitelisted in range', async () => {
          eventLimits.kind.whitelist = [[1, 5]]
          event.kind = EventKinds.REACTION
          expect(await (handler as any).canAcceptEvent(event)).to.equal('blocked: event kind 7 not allowed')
        })
      })
    })
  })

  describe('isEventValid', () => {
    beforeEach(() => {
      event = {
        id: 'e527fe8b0f64a38c6877f943a9e8841074056ba72aceb31a4c85e6d10b27095a',
        pubkey: '55b702c167c85eb1c2d5ab35d68bedd1a35b94c01147364d2395c2f66f35a503',
        created_at: 1564498626,
        kind: 0,
        tags: [],
        content:
          '{"name":"ottman@minds.io","about":"","picture":"https://feat-2311-nostr.minds.io/icon/1002952989368913934/medium/1564498626/1564498626/1653379539"}',
        sig: 'd1de98733de2b412549aa64454722d9b66ab3c68e9e0d0f9c5d42e7bd54c30a06174364b683d2c8dbb386ff47f31e6cb7e2f3c3498d8819ee80421216c8309a9',
      }
    })

    it('returns reason if request to vanish relay tag does not match relay URL', async () => {
      const privkey = '0000000000000000000000000000000000000000000000000000000000000001'
      const unsignedEvent = await identifyEvent({
        pubkey: '79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798',
        created_at: 1700000000,
        kind: EventKinds.REQUEST_TO_VANISH,
        tags: [[EventTags.Relay, 'wss://another-relay.example']],
        content: '',
      })
      const vanishEvent = await signEvent(privkey)(unsignedEvent)

      return expect((handler as any).isEventValid(vanishEvent)).to.eventually.equal(
        'invalid: request to vanish relay tag invalid',
      )
    })

    it('returns undefined if event is valid', () => {
      return expect((handler as any).isEventValid(event)).to.eventually.be.undefined
    })

    it('returns reason if event id is not valid', () => {
      event.id = 'wrong'
      return expect((handler as any).isEventValid(event)).to.eventually.equal('invalid: event id does not match')
    })

    it('returns reason if event signature is not valid', () => {
      event.sig = 'wrong'
      return expect((handler as any).isEventValid(event)).to.eventually.equal(
        'invalid: event signature verification failed',
      )
    })

    describe('NIP-17 inner event blocking', () => {
      // Use a known private key to generate valid events for kinds 13, 14, 15.
      // The private key is the smallest valid secp256k1 scalar (value = 1).
      const PRIVKEY = '0000000000000000000000000000000000000000000000000000000000000001'

      async function makeValidEvent(kind: EventKinds): Promise<Event> {
        const unsigned = await identifyEvent({
          pubkey: '79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798',
          created_at: 1700000000,
          kind,
          tags: [],
          content: '',
        })
        return signEvent(PRIVKEY)(unsigned)
      }

      it('blocks kind 13 (Seal) with a clear rejection message', async () => {
        const sealEvent = await makeValidEvent(EventKinds.SEAL)
        const reason = await (handler as any).isEventValid(sealEvent)
        expect(reason).to.include('blocked')
        expect(reason).to.include('13')
      })

      it('blocks kind 14 (Direct Message) with a clear rejection message', async () => {
        const dmEvent = await makeValidEvent(EventKinds.DIRECT_MESSAGE)
        const reason = await (handler as any).isEventValid(dmEvent)
        expect(reason).to.include('blocked')
        expect(reason).to.include('14')
      })

      it('blocks kind 15 (File Message) with a clear rejection message', async () => {
        const fileEvent = await makeValidEvent(EventKinds.FILE_MESSAGE)
        const reason = await (handler as any).isEventValid(fileEvent)
        expect(reason).to.include('blocked')
        expect(reason).to.include('15')
      })

      it('does not block a regular kind 1 event', async () => {
        const textNote = await makeValidEvent(EventKinds.TEXT_NOTE)
        const reason = await (handler as any).isEventValid(textNote)
        expect(reason).to.be.undefined
      })

      it('does not block a kind 1059 (Gift Wrap) event', async () => {
        const giftWrap = await makeValidEvent(EventKinds.GIFT_WRAP)
        const reason = await (handler as any).isEventValid(giftWrap)
        expect(reason).to.be.undefined
      })

      it('blocks kind 444 (Marmot Welcome rumor) with a clear rejection message', async () => {
        const welcomeRumor = await makeValidEvent(EventKinds.MARMOT_WELCOME_RUMOR)
        const reason = await (handler as any).isEventValid(welcomeRumor)
        expect(reason).to.include('blocked')
        expect(reason).to.include('444')
      })

      it('does not block a kind 445 (Marmot Group Event)', async () => {
        const groupEvent = await makeValidEvent(EventKinds.MARMOT_GROUP_EVENT)
        const reason = await (handler as any).isEventValid(groupEvent)
        expect(reason).to.be.undefined
      })
    })
  })

  describe('isBlockedByRequestToVanish', () => {
    beforeEach(() => {
      handler = new EventMessageHandler(
        {} as any,
        () => null,
        {} as any,
        userRepository,
        () =>
          ({
            info: { relay_url: 'relay_url' },
          }) as any,
        {} as any,
        { hasKey: async () => false, setKey: async () => true } as any,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )
    })

    it('returns undefined for request to vanish events', async () => {
      event.kind = EventKinds.REQUEST_TO_VANISH

      return expect((handler as any).isBlockedByRequestToVanish(event)).to.eventually.be.undefined
    })

    it("returns undefined if event pubkey equals relay's own public key", async () => {
      sandbox.stub(EventMessageHandler.prototype, 'getRelayPublicKey' as any).returns(event.pubkey)

      return expect((handler as any).isBlockedByRequestToVanish(event)).to.eventually.be.undefined
    })
  })

  describe('isRateLimited', () => {
    let eventLimits: EventLimits
    let settings: Settings
    let rateLimiterHitStub: SinonStub
  describe('isBannedEvent', () => {
    let isEventBanned: SinonStub

    beforeEach(() => {
      isEventBanned = sandbox.stub()
      handler = new EventMessageHandler(
        {} as any,
        () => null,
        { isEventBanned } as any,
        userRepository,
        () => ({ info: { relay_url: 'relay_url' } }) as any,
        {} as any,
        { hasKey: async () => false, setKey: async () => true } as any,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )
    })

    it('refuses an event the relay banned', async () => {
      isEventBanned.resolves(true)

      expect(await (handler as any).isBannedEvent(event)).to.equal('blocked: this event has been banned by the relay')
      expect(isEventBanned).to.have.been.calledOnceWithExactly(event.id)
    })

    it('lets an event that is not banned through', async () => {
      isEventBanned.resolves(false)

      expect(await (handler as any).isBannedEvent(event)).to.be.undefined
    })
  })

    let userRepository: IUserRepository
    let getClientAddressStub: Sinon.SinonStub
    let webSocket: IWebSocketAdapter

    beforeEach(() => {
      eventLimits = {
        rateLimits: [],
      }
      settings = {
        info: {
          relay_url: 'relay_url',
        },
        limits: {
          event: eventLimits,
        },
      } as any
      rateLimiterHitStub = sandbox.stub().resolves({ limited: false })
      getClientAddressStub = sandbox.stub()
      webSocket = {
        getClientAddress: getClientAddressStub,
      } as any
      userRepository = {
        isVanished: async () => false,
      } as any
      handler = new EventMessageHandler(
        webSocket,
        () => null,
        {} as any,
        userRepository,
        () => settings,
        {} as any,
        { hasKey: async () => false, setKey: async () => true } as any,
        () => ({ hit: rateLimiterHitStub }),
        {} as any,
      )
    })

    it('fulfills with false if limits setting is not set', async () => {
      settings.limits = undefined
      return expect((handler as any).isRateLimited(event)).to.eventually.deep.equal({ status: 'allowed' })
    })

    it('fulfills with false if event limits setting is not set', async () => {
      settings.limits.event = undefined
      return expect((handler as any).isRateLimited(event)).to.eventually.deep.equal({ status: 'allowed' })
    })

    it('fulfills with false if rate limits setting is not set', async () => {
      eventLimits.rateLimits = undefined
      return expect((handler as any).isRateLimited(event)).to.eventually.deep.equal({ status: 'allowed' })
    })

    it('fulfills with false if rate limits setting is empty', async () => {
      eventLimits.rateLimits = []
      return expect((handler as any).isRateLimited(event)).to.eventually.deep.equal({ status: 'allowed' })
    })

    it("fulfills with false if event pubkey equals relay's own public key", async () => {
      sandbox.stub(EventMessageHandler.prototype, 'getRelayPublicKey' as any).returns(event.pubkey)
      eventLimits.rateLimits = [
        {
          period: 60000,
          rate: 1,
        },
      ]

      const actualResult = await (handler as any).isRateLimited(event)

      expect(actualResult.status).to.equal('allowed')
      expect(rateLimiterHitStub).not.to.have.been.called
    })

    it('skips rate limiter if IP is whitelisted', async () => {
      eventLimits.rateLimits = [
        {
          period: 60000,
          rate: 1,
        },
      ]
      eventLimits.whitelists = {}
      eventLimits.whitelists.ipAddresses = ['2604:a880:cad:d0::e7e:7001']
      getClientAddressStub.returns('2604:a880:cad:d0::e7e:7001')

      const actualResult = await (handler as any).isRateLimited(event)

      expect(actualResult.status).to.equal('allowed')
      expect(rateLimiterHitStub).not.to.have.been.called
    })

    it('calls rate limiter if IP is not whitelisted', async () => {
      eventLimits.rateLimits = [
        {
          period: 60000,
          rate: 1,
        },
      ]
      eventLimits.whitelists = {}
      eventLimits.whitelists.ipAddresses = ['::1']
      getClientAddressStub.returns('2604:a880:cad:d0::e7e:7001')

      await (handler as any).isRateLimited(event)

      expect(rateLimiterHitStub).to.have.been.called
    })

    it('skips rate limiter if pubkey is whitelisted', async () => {
      eventLimits.rateLimits = [
        {
          period: 60000,
          rate: 1,
        },
      ]
      eventLimits.whitelists = {}
      eventLimits.whitelists.pubkeys = [event.pubkey]

      const actualResult = await (handler as any).isRateLimited(event)

      expect(actualResult.status).to.equal('allowed')
      expect(rateLimiterHitStub).not.to.have.been.called
    })

    it('calls rate limiter if pubkey is not whitelisted', async () => {
      eventLimits.rateLimits = [
        {
          period: 60000,
          rate: 1,
        },
      ]
      eventLimits.whitelists = {}
      eventLimits.whitelists.pubkeys = ['other']

      await (handler as any).isRateLimited(event)

      expect(rateLimiterHitStub).to.have.been.called
    })

    it('calls hit with given rate limit settings', async () => {
      eventLimits.rateLimits = [
        {
          period: 60000,
          rate: 1,
        },
        {
          kinds: [1],
          period: 60000,
          rate: 2,
        },
        {
          kinds: [[0, 3]],
          period: 86400000,
          rate: 3,
        },
      ]

      await (handler as any).isRateLimited(event)

      expect(rateLimiterHitStub).to.have.been.calledThrice
      expect(rateLimiterHitStub.firstCall).to.have.been.calledWithExactly(
        'ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff:events:60000',
        1,
        {
          period: 60000,
          rate: 1,
        },
      )
      expect(rateLimiterHitStub.secondCall).to.have.been.calledWithExactly(
        'ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff:events:60000:[1]',
        1,
        {
          period: 60000,
          rate: 2,
        },
      )
      expect(rateLimiterHitStub.thirdCall).to.have.been.calledWithExactly(
        'ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff:events:86400000:[[0,3]]',
        1,
        {
          period: 86400000,
          rate: 3,
        },
      )
    })

    it('fulfills with false if not rate limited', async () => {
      eventLimits.rateLimits = [
        {
          period: 60000,
          rate: 1,
        },
        {
          kinds: [0],
          period: 60000,
          rate: 2,
        },
      ]

      rateLimiterHitStub.resolves({ limited: false })

      const actualResult = await (handler as any).isRateLimited(event)

      expect(rateLimiterHitStub).to.have.been.calledOnceWithExactly(
        'ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff:events:60000',
        1,
        {
          period: 60000,
          rate: 1,
        },
      )
      expect(actualResult.status).to.equal('allowed')
    })

    it('fulfills with the tripped period if rate limited by second rate limit setting', async () => {
      eventLimits.rateLimits = [
        {
          period: 60000,
          rate: 1,
        },
        {
          kinds: [0],
          period: 60000,
          rate: 2,
        },
        {
          kinds: [[0, 5]],
          period: 180,
          rate: 3,
        },
      ]

      rateLimiterHitStub.onFirstCall().resolves({ limited: false })
      rateLimiterHitStub.onSecondCall().resolves({ limited: true, retryAfterMs: 180 })

      const actualResult = await (handler as any).isRateLimited(event)

      expect(rateLimiterHitStub.firstCall).to.have.been.calledWithExactly(
        'ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff:events:60000',
        1,
        {
          period: 60000,
          rate: 1,
        },
      )
      expect(rateLimiterHitStub.secondCall).to.have.been.calledWithExactly(
        'ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff:events:180:[[0,5]]',
        1,
        {
          period: 180,
          rate: 3,
        },
      )
      expect(actualResult).to.deep.equal({ status: 'limited', retryAfterMs: 180 })
    })

    it('stops hitting subsequent rate limit windows once one is exceeded', async () => {
      eventLimits.rateLimits = [
        {
          period: 60000,
          rate: 1,
        },
        {
          period: 180,
          rate: 3,
        },
      ]

      rateLimiterHitStub.onFirstCall().resolves({ limited: true, retryAfterMs: 60000 })

      const actualResult = await (handler as any).isRateLimited(event)

      expect(rateLimiterHitStub).to.have.been.calledOnce
      expect(actualResult).to.deep.equal({ status: 'limited', retryAfterMs: 60000 })
    })

    it('fails closed when the rate limiter backend is unavailable', async () => {
      eventLimits.rateLimits = [
        {
          period: 60000,
          rate: 1,
        },
      ]
      rateLimiterHitStub.rejects(new Error('redis unavailable'))

      const actualResult = await (handler as any).isRateLimited(event)

      expect(actualResult).to.deep.equal({ status: 'unavailable' })
      expect(rateLimiterHitStub).to.have.been.calledOnce
    })

    describe('subscription plans', () => {
      const DAY = 86_400_000
      const PUBKEY = 'f'.repeat(64)
      let subscriptionFindByPubkeyStub: SinonStub
      let cacheStub: { getKey: SinonStub; setKey: SinonStub }
      let subscriber: Event

      const subscription = (overrides: Partial<UserSubscription> = {}): UserSubscription => ({
        pubkey: PUBKEY,
        planId: 'premium',
        status: SubscriptionStatus.ACTIVE,
        currentPeriodStart: new Date(Date.now() - 10 * DAY),
        currentPeriodEnd: new Date(Date.now() + 20 * DAY),
        graceEndsAt: new Date(Date.now() + 23 * DAY),
        cancelAtPeriodEnd: false,
        createdAt: new Date(),
        updatedAt: new Date(),
        ...overrides,
      })

      beforeEach(() => {
        subscriber = { ...event, pubkey: PUBKEY, kind: 1 }
        eventLimits.rateLimits = [{ period: 60000, rate: 1 }]
        settings.payments = {
          enabled: true,
          feeSchedules: { admission: [] },
          subscriptionPlans: [
            {
              id: 'premium',
              amount: 5000000n,
              intervalSeconds: 2_592_000,
              graceSeconds: 259_200,
              limits: { rateLimits: [{ period: 60000, rate: 100 }] },
            },
            { id: 'basic', amount: 1000000n, intervalSeconds: 2_592_000, graceSeconds: 259_200 },
          ],
        } as any
        rateLimiterHitStub.resolves({ limited: false })
        subscriptionFindByPubkeyStub = sandbox.stub().resolves(subscription())
        cacheStub = { getKey: sandbox.stub().resolves(null), setKey: sandbox.stub().resolves(true) }
        handler = new EventMessageHandler(
          webSocket,
          () => null,
          {} as any,
          userRepository,
          () => settings,
          {} as any,
          cacheStub as any,
          () => ({ hit: rateLimiterHitStub }),
          {} as any,
          { findByPubkey: subscriptionFindByPubkeyStub } as any,
        )
      })

      it('holds a subscriber to the limits of their plan instead of the global ones, keyed the same way', async () => {
        await expect((handler as any).isRateLimited(subscriber)).to.eventually.deep.equal({ status: 'allowed' })

        expect(rateLimiterHitStub).to.have.been.calledOnceWithExactly(`${PUBKEY}:events:60000`, 1, {
          period: 60000,
          rate: 100,
        })
      })

      it('holds everyone else to the global limits', async () => {
        subscriptionFindByPubkeyStub.resolves(undefined)

        await (handler as any).isRateLimited(subscriber)

        expect(rateLimiterHitStub).to.have.been.calledOnceWithExactly(`${PUBKEY}:events:60000`, 1, {
          period: 60000,
          rate: 1,
        })
      })

      it('limits a subscriber who tops the plan limit', async () => {
        rateLimiterHitStub.resolves({ limited: true })

        await expect((handler as any).isRateLimited(subscriber)).to.eventually.deep.equal({ status: 'limited', retryAfterMs: 60000 })
      })

      it('keeps the global limits for a plan that has none of its own', async () => {
        subscriptionFindByPubkeyStub.resolves(subscription({ planId: 'basic' }))

        await (handler as any).isRateLimited(subscriber)

        expect(rateLimiterHitStub.firstCall.args[2]).to.deep.equal({ period: 60000, rate: 1 })
      })

      it('lets a plan with an empty list of limits send without limit', async () => {
        settings.payments.subscriptionPlans[0].limits.rateLimits = []

        await expect((handler as any).isRateLimited(subscriber)).to.eventually.deep.equal({ status: 'allowed' })

        expect(rateLimiterHitStub).not.to.have.been.called
      })

      it('replaces the whole global list, including limits for kinds the plan does not mention', async () => {
        eventLimits.rateLimits = [
          { period: 60000, rate: 1, kinds: [1] },
          { period: 3600000, rate: 5 },
        ]

        await (handler as any).isRateLimited(subscriber)

        expect(rateLimiterHitStub).to.have.been.calledOnce
        expect(rateLimiterHitStub.firstCall.args[2]).to.deep.equal({ period: 60000, rate: 100 })
      })

      it('applies the plan limits for the kinds the plan limits name, as the global ones do', async () => {
        settings.payments.subscriptionPlans[0].limits.rateLimits = [{ period: 60000, rate: 100, kinds: [7] }]

        await (handler as any).isRateLimited(subscriber)

        expect(rateLimiterHitStub).not.to.have.been.called
      })

      it('falls back to the global limits once the subscription expired', async () => {
        subscriptionFindByPubkeyStub.resolves(subscription({ status: SubscriptionStatus.EXPIRED }))

        await (handler as any).isRateLimited(subscriber)

        expect(rateLimiterHitStub.firstCall.args[2]).to.deep.equal({ period: 60000, rate: 1 })
      })

      it('falls back to the global limits when the period and grace have both passed, before the sweep ran', async () => {
        subscriptionFindByPubkeyStub.resolves(
          subscription({
            currentPeriodEnd: new Date(Date.now() - 5 * DAY),
            graceEndsAt: new Date(Date.now() - DAY),
          }),
        )

        await (handler as any).isRateLimited(subscriber)

        expect(rateLimiterHitStub.firstCall.args[2]).to.deep.equal({ period: 60000, rate: 1 })
      })

      it('keeps the plan limits through the grace period', async () => {
        subscriptionFindByPubkeyStub.resolves(
          subscription({
            status: SubscriptionStatus.PAST_DUE,
            currentPeriodEnd: new Date(Date.now() - DAY),
            graceEndsAt: new Date(Date.now() + 2 * DAY),
          }),
        )

        await (handler as any).isRateLimited(subscriber)

        expect(rateLimiterHitStub.firstCall.args[2]).to.deep.equal({ period: 60000, rate: 100 })
      })

      it('falls back to the global limits when the plan was removed from the settings', async () => {
        subscriptionFindByPubkeyStub.resolves(subscription({ planId: 'retired' }))

        await (handler as any).isRateLimited(subscriber)

        expect(rateLimiterHitStub.firstCall.args[2]).to.deep.equal({ period: 60000, rate: 1 })
      })

      it('still lets a whitelisted pubkey send without limit', async () => {
        ;(eventLimits as any).whitelists = { pubkeys: [PUBKEY] }

        await expect((handler as any).isRateLimited(subscriber)).to.eventually.deep.equal({ status: 'allowed' })

        expect(rateLimiterHitStub).not.to.have.been.called
      })

      describe('when subscriptions are not in use', () => {
        it('does not look at subscriptions while payments are off', async () => {
          settings.payments.enabled = false

          await (handler as any).isRateLimited(subscriber)

          expect(subscriptionFindByPubkeyStub).not.to.have.been.called
          expect(cacheStub.getKey).not.to.have.been.called
          expect(rateLimiterHitStub.firstCall.args[2]).to.deep.equal({ period: 60000, rate: 1 })
        })

        it('does not look at subscriptions when no plan is configured', async () => {
          settings.payments.subscriptionPlans = []

          await (handler as any).isRateLimited(subscriber)

          expect(subscriptionFindByPubkeyStub).not.to.have.been.called
          expect(cacheStub.getKey).not.to.have.been.called
        })

        it('does not look at subscriptions when no plan has limits of its own', async () => {
          delete settings.payments.subscriptionPlans[0].limits

          await (handler as any).isRateLimited(subscriber)

          expect(subscriptionFindByPubkeyStub).not.to.have.been.called
          expect(cacheStub.getKey).not.to.have.been.called
        })
      })

      describe('caching', () => {
        it('reads the plan from the database once and caches it, no longer than the usual 300s', async () => {
          await (handler as any).isRateLimited(subscriber)

          expect(subscriptionFindByPubkeyStub).to.have.been.calledOnceWithExactly(PUBKEY)
          expect(cacheStub.setKey).to.have.been.calledOnceWithExactly(`${PUBKEY}:subscription-plan`, 'plan:premium', 300)
        })

        it('uses the cached plan without reading the database', async () => {
          cacheStub.getKey.withArgs(`${PUBKEY}:subscription-plan`).resolves('plan:premium')

          await (handler as any).isRateLimited(subscriber)

          expect(subscriptionFindByPubkeyStub).not.to.have.been.called
          expect(rateLimiterHitStub.firstCall.args[2]).to.deep.equal({ period: 60000, rate: 100 })
        })

        it('uses a cached "no plan" without reading the database', async () => {
          cacheStub.getKey.withArgs(`${PUBKEY}:subscription-plan`).resolves('none')

          await (handler as any).isRateLimited(subscriber)

          expect(subscriptionFindByPubkeyStub).not.to.have.been.called
          expect(rateLimiterHitStub.firstCall.args[2]).to.deep.equal({ period: 60000, rate: 1 })
        })

        it('keeps a plan whose id is "none" apart from "no plan"', async () => {
          settings.payments.subscriptionPlans[0].id = 'none'
          cacheStub.getKey.withArgs(`${PUBKEY}:subscription-plan`).resolves('plan:none')

          await (handler as any).isRateLimited(subscriber)

          expect(rateLimiterHitStub.firstCall.args[2]).to.deep.equal({ period: 60000, rate: 100 })
        })

        it('caches "no plan" for 60s', async () => {
          subscriptionFindByPubkeyStub.resolves(undefined)

          await (handler as any).isRateLimited(subscriber)

          expect(cacheStub.setKey).to.have.been.calledOnceWithExactly(`${PUBKEY}:subscription-plan`, 'none', 60)
        })

        it('caches "no plan" for a full 60s after the subscription expired, not just until its past end', async () => {
          subscriptionFindByPubkeyStub.resolves(
            subscription({ status: SubscriptionStatus.EXPIRED, currentPeriodEnd: new Date(Date.now() - 5 * DAY) }),
          )

          await (handler as any).isRateLimited(subscriber)

          expect(cacheStub.setKey).to.have.been.calledOnceWithExactly(`${PUBKEY}:subscription-plan`, 'none', 60)
        })

        it('reads the subscription once for a message that is rate limited and then checked for admission', async () => {
          sandbox.stub(EventMessageHandler.prototype, 'getRelayPublicKey' as any).returns('a'.repeat(64))
          userRepository.findByPubkey = sandbox.stub().resolves({ isAdmitted: true, balance: 0n })

          await (handler as any).isRateLimited(subscriber)
          await expect((handler as any).isUserAdmitted(subscriber)).to.eventually.be.undefined

          expect(subscriptionFindByPubkeyStub).to.have.been.calledOnce
        })

        it('reads the subscription again for the next message of the same sender', async () => {
          sandbox.stub(EventMessageHandler.prototype, 'getRelayPublicKey' as any).returns('a'.repeat(64))
          userRepository.findByPubkey = sandbox.stub().resolves({ isAdmitted: true, balance: 0n })

          await (handler as any).isRateLimited(subscriber)
          await (handler as any).isRateLimited({ ...subscriber, id: 'e'.repeat(64) })

          expect(subscriptionFindByPubkeyStub).to.have.been.calledTwice
        })

        it('caches the plan no longer than access lasts', async () => {
          subscriptionFindByPubkeyStub.resolves(
            subscription({ currentPeriodEnd: new Date(Date.now() + 20_000), graceEndsAt: new Date(Date.now() + 40_000) }),
          )

          await (handler as any).isRateLimited(subscriber)

          const [, , ttl] = cacheStub.setKey.firstCall.args
          expect(ttl).to.be.within(39, 41)
        })

        it('reads the database when the cache cannot be read', async () => {
          cacheStub.getKey.rejects(new Error('cache unavailable'))

          await (handler as any).isRateLimited(subscriber)

          expect(subscriptionFindByPubkeyStub).to.have.been.calledOnce
          expect(rateLimiterHitStub.firstCall.args[2]).to.deep.equal({ period: 60000, rate: 100 })
        })

        it('falls back to the global limits when the subscription cannot be read, and caches nothing', async () => {
          subscriptionFindByPubkeyStub.rejects(new Error('db unavailable'))

          await expect((handler as any).isRateLimited(subscriber)).to.eventually.deep.equal({ status: 'allowed' })

          expect(rateLimiterHitStub.firstCall.args[2]).to.deep.equal({ period: 60000, rate: 1 })
          expect(cacheStub.setKey).not.to.have.been.called
        })
      })
    })
  })

  describe('isUserAdmitted', () => {
    let settings: Settings
    let userRepository: IUserRepository
    let getClientAddressStub: SinonStub
    let webSocket: IWebSocketAdapter
    let getRelayPublicKeyStub: SinonStub
    let userRepositoryFindByPubkeyStub: SinonStub
    let cacheStub: any

    beforeEach(() => {
      settings = {
        info: {
          relay_url: 'relay_url',
        },
        payments: {
          enabled: true,
          feeSchedules: {
            admission: [
              {
                enabled: true,
                amount: 1000n,
                whitelists: {
                  pubkeys: [],
                  event_kinds: [],
                },
              },
            ],
          },
        },
        limits: {
          event: {
            pubkey: {
              minBalance: 0n,
            },
          },
        },
      } as any
      event = {
        content: 'hello',
        created_at: 1665546189,
        id: 'f'.repeat(64),
        kind: 1,
        pubkey: 'f'.repeat(64),
        sig: 'f'.repeat(128),
        tags: [],
      }
      getRelayPublicKeyStub = sandbox.stub(EventMessageHandler.prototype, 'getRelayPublicKey' as any)
      getClientAddressStub = sandbox.stub()
      userRepositoryFindByPubkeyStub = sandbox.stub()
      webSocket = {
        getClientAddress: getClientAddressStub,
      } as any
      userRepository = {
        findByPubkey: userRepositoryFindByPubkeyStub,
        isVanished: async () => false,
      } as any
      cacheStub = {
        hasKey: sandbox.stub().resolves(false),
        getKey: sandbox.stub().resolves(null),
        setKey: sandbox.stub().resolves(true),
        deleteKey: sandbox.stub().resolves(1),
      }
      handler = new EventMessageHandler(
        webSocket,
        () => null,
        {} as any,
        userRepository,
        () => settings,
        {} as any,
        cacheStub,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )
    })

    it('fulfills with undefined if payments are disabled', async () => {
      settings.payments.enabled = false

      return expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
    })

    it("fulfills with undefined if event pubkey equals relay's own public key", async () => {
      getRelayPublicKeyStub.returns(event.pubkey)

      return expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
    })

    it('fulfills with undefined if fee schedules are not set', async () => {
      settings.payments.feeSchedules = undefined

      return expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
    })

    it('fulfills with undefined if admission fee schedules are not set', async () => {
      settings.payments.feeSchedules.admission = undefined

      return expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
    })

    it('fulfills with undefined if there are no admission fee schedules', async () => {
      settings.payments.feeSchedules.admission = []

      return expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
    })

    it('fulfills with undefined if there are no enabled admission fee schedules', async () => {
      settings.payments.feeSchedules.admission[0].enabled = false

      return expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
    })

    it('fulfills with undefined if admission fee schedule is waived for pubkey', async () => {
      settings.payments.feeSchedules.admission[0].whitelists.pubkeys.push(event.pubkey)

      return expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
    })

    it('fulfills with undefined if admission fee schedule is waived for event kind', async () => {
      event.kind = EventKinds.ZAP_RECEIPT
      settings.payments.feeSchedules.admission[0].whitelists.event_kinds.push(EventKinds.ZAP_RECEIPT)

      return expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
    })

    it('fulfills with undefined if admission fee schedule is waived for event kind range', async () => {
      event.kind = EventKinds.TEXT_NOTE
      settings.payments.feeSchedules.admission[0].whitelists.event_kinds.push([
        EventKinds.SET_METADATA,
        EventKinds.RECOMMEND_SERVER,
      ])

      return expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
    })

    it('fulfills with reason if admission fee schedule is not waived for event kind range', async () => {
      event.kind = EventKinds.CONTACT_LIST
      settings.payments.feeSchedules.admission[0].whitelists.event_kinds.push([
        EventKinds.SET_METADATA,
        EventKinds.RECOMMEND_SERVER,
      ])

      return expect((handler as any).isUserAdmitted(event)).to.eventually.equal('blocked: pubkey not admitted')
    })

    it('fulfills with reason if user is not found', async () => {
      return expect((handler as any).isUserAdmitted(event)).to.eventually.equal('blocked: pubkey not admitted')
    })

    it('fulfills with reason if user is not admitted', async () => {
      userRepositoryFindByPubkeyStub.resolves({ isAdmitted: false, isVanished: false })

      return expect((handler as any).isUserAdmitted(event)).to.eventually.equal('blocked: pubkey not admitted')
    })

    it('fulfills with reason if user is not admitted', async () => {
      userRepositoryFindByPubkeyStub.resolves({ isAdmitted: false, isVanished: false })

      return expect((handler as any).isUserAdmitted(event)).to.eventually.equal('blocked: pubkey not admitted')
    })

    it('fulfills with reason if user does not meet minimum balance', async () => {
      settings.limits.event.pubkey.minBalance = 1000n
      userRepositoryFindByPubkeyStub.resolves({ isAdmitted: true, isVanished: false, balance: 999n })

      return expect((handler as any).isUserAdmitted(event)).to.eventually.equal('blocked: insufficient balance')
    })

    it('fulfills with undefined if user is admitted', async () => {
      settings.limits.event.pubkey.minBalance = 0n
      userRepositoryFindByPubkeyStub.resolves({ isAdmitted: true, isVanished: false })

      return expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
    })

    describe('NIP-43 membership', () => {
      beforeEach(() => {
        settings.payments.enabled = false
        ;(settings as any).nip43 = { enabled: true }
      })

      it('fulfills with restricted reason if user is not admitted and payments are disabled', async () => {
        userRepositoryFindByPubkeyStub.resolves(undefined)

        return expect((handler as any).isUserAdmitted(event)).to.eventually.contain('restricted:')
      })

      it('fulfills with restricted reason if user exists but is not admitted', async () => {
        userRepositoryFindByPubkeyStub.resolves({ isAdmitted: false, isVanished: false })

        return expect((handler as any).isUserAdmitted(event)).to.eventually.contain('restricted:')
      })

      it('fulfills with undefined if user is admitted', async () => {
        userRepositoryFindByPubkeyStub.resolves({ isAdmitted: true, isVanished: false })

        return expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
      })

      it('fulfills with undefined for a join request from a non-member', async () => {
        event.kind = EventKinds.NIP43_JOIN_REQUEST
        userRepositoryFindByPubkeyStub.resolves(undefined)

        return expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
      })

      it('fulfills with undefined for a leave request from a non-member', async () => {
        event.kind = EventKinds.NIP43_LEAVE_REQUEST
        userRepositoryFindByPubkeyStub.resolves(undefined)

        return expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
      })

      // Not because publishing 28935 is valid — it never is — but so the event
      // reaches InviteRequestEventStrategy and the client is told to use a REQ.
      // Non-members are exactly who gets this wrong, so they must not be the only
      // ones who never see that message.
      it('fulfills with undefined for an invite request from a non-member', async () => {
        event.kind = EventKinds.NIP43_INVITE_REQUEST
        userRepositoryFindByPubkeyStub.resolves(undefined)

        return expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
      })

      it('skips the minimum balance check when payments are disabled', async () => {
        settings.limits.event.pubkey.minBalance = 1000n
        userRepositoryFindByPubkeyStub.resolves({ isAdmitted: true, isVanished: false, balance: 0n })

        return expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
      })
    })

    describe('caching', () => {
      it('falls back to repository lookup when cache read fails', async () => {
        cacheStub.getKey.rejects(new Error('cache unavailable'))
        settings.limits.event.pubkey.minBalance = 100n
        userRepositoryFindByPubkeyStub.resolves({ isAdmitted: true, balance: 150n })

        await expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined

        expect(userRepositoryFindByPubkeyStub).to.have.been.calledWithExactly(event.pubkey)
        expect(cacheStub.setKey).to.have.been.calledWith(`${event.pubkey}:is-admitted`, CacheAdmissionState.ADMITTED, 300)
      })

      it('turns away and uncaches a member who left while the admitted verdict was being cached', async () => {
        userRepositoryFindByPubkeyStub
          .onFirstCall()
          .resolves({ isAdmitted: true, balance: 0n })
          .onSecondCall()
          .resolves({ isAdmitted: false, balance: 0n })

        await expect((handler as any).isUserAdmitted(event)).to.eventually.equal('blocked: pubkey not admitted')

        expect(cacheStub.deleteKey).to.have.been.calledOnceWithExactly(`${event.pubkey}:is-admitted`)
      })

      it('reads the admission again only once the admitted verdict is cached', async () => {
        userRepositoryFindByPubkeyStub.resolves({ isAdmitted: true, balance: 0n })
        let finishCaching: (value: boolean) => void = () => undefined
        cacheStub.setKey.returns(new Promise<boolean>((resolve) => (finishCaching = resolve)))

        const admission = (handler as any).isUserAdmitted(event)
        await new Promise((resolve) => setImmediate(resolve))

        expect(userRepositoryFindByPubkeyStub).to.have.been.calledOnce

        finishCaching(true)
        await expect(admission).to.eventually.be.undefined

        expect(userRepositoryFindByPubkeyStub).to.have.been.calledTwice
        expect(cacheStub.deleteKey).not.to.have.been.called
      })

      it('removes the admitted entry and asks the sender to retry when the second read fails', async () => {
        userRepositoryFindByPubkeyStub
          .onFirstCall()
          .resolves({ isAdmitted: true, balance: 0n })
          .onSecondCall()
          .rejects(new Error('database unavailable'))

        await expect((handler as any).isUserAdmitted(event)).to.eventually.equal(
          'error: unable to check admission, please retry',
        )

        expect(cacheStub.deleteKey).to.have.been.calledOnceWithExactly(`${event.pubkey}:is-admitted`)
      })

      it('still asks the sender to retry when the entry could not be removed after a failed second read', async () => {
        cacheStub.deleteKey.rejects(new Error('cache unavailable'))
        userRepositoryFindByPubkeyStub
          .onFirstCall()
          .resolves({ isAdmitted: true, balance: 0n })
          .onSecondCall()
          .rejects(new Error('database unavailable'))

        await expect((handler as any).isUserAdmitted(event)).to.eventually.equal(
          'error: unable to check admission, please retry',
        )
      })

      it('admits without a second read when the verdict could not be cached', async () => {
        cacheStub.setKey.rejects(new Error('cache unavailable'))
        userRepositoryFindByPubkeyStub.resolves({ isAdmitted: true, balance: 0n })

        await expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined

        expect(userRepositoryFindByPubkeyStub).to.have.been.calledOnce
      })

      it('still turns the member away when the entry of a member who left could not be deleted', async () => {
        cacheStub.deleteKey.rejects(new Error('cache unavailable'))
        userRepositoryFindByPubkeyStub
          .onFirstCall()
          .resolves({ isAdmitted: true, balance: 0n })
          .onSecondCall()
          .resolves(undefined)

        await expect((handler as any).isUserAdmitted(event)).to.eventually.equal('blocked: pubkey not admitted')
      })

      it('fulfills with undefined and uses cache hit for admitted user without hitting DB', async () => {
        cacheStub.getKey.resolves(CacheAdmissionState.ADMITTED)

        await expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
        expect(userRepositoryFindByPubkeyStub).not.to.have.been.called
      })

      it('fulfills with reason and uses cache hit for blocked user without hitting DB', async () => {
        cacheStub.getKey.resolves(CacheAdmissionState.BLOCKED_NOT_ADMITTED)

        await expect((handler as any).isUserAdmitted(event)).to.eventually.equal('blocked: pubkey not admitted')
        expect(userRepositoryFindByPubkeyStub).not.to.have.been.called
      })

      it('fulfills with reason and uses cache hit for insufficient balance without hitting DB', async () => {
        cacheStub.getKey.resolves(CacheAdmissionState.BLOCKED_INSUFFICIENT_BALANCE)

        await expect((handler as any).isUserAdmitted(event)).to.eventually.equal('blocked: insufficient balance')
        expect(userRepositoryFindByPubkeyStub).not.to.have.been.called
      })

      it('caches blocked status with 60s ttl when user is not found', async () => {
        userRepositoryFindByPubkeyStub.resolves(undefined)

        await (handler as any).isUserAdmitted(event)
        expect(cacheStub.setKey).to.have.been.calledWith(
          `${event.pubkey}:is-admitted`,
          CacheAdmissionState.BLOCKED_NOT_ADMITTED,
          60,
        )
      })

      it('caches insufficient balance status with 60s ttl when user balance is too low', async () => {
        settings.limits.event.pubkey.minBalance = 100n
        userRepositoryFindByPubkeyStub.resolves({ isAdmitted: true, balance: 50n })

        await (handler as any).isUserAdmitted(event)
        expect(cacheStub.setKey).to.have.been.calledWith(
          `${event.pubkey}:is-admitted`,
          CacheAdmissionState.BLOCKED_INSUFFICIENT_BALANCE,
          60,
        )
      })

      it('caches admitted status with 300s ttl when user is admitted and has balance', async () => {
        settings.limits.event.pubkey.minBalance = 100n
        userRepositoryFindByPubkeyStub.resolves({ isAdmitted: true, balance: 150n })

        await (handler as any).isUserAdmitted(event)
        expect(cacheStub.setKey).to.have.been.calledWith(
          `${event.pubkey}:is-admitted`,
          CacheAdmissionState.ADMITTED,
          300,
        )
      })
    })

    describe('subscriptions', () => {
      const DAY = 86_400_000
      let subscriptionFindByPubkeyStub: SinonStub

      const subscription = (overrides: Partial<UserSubscription> = {}): UserSubscription => ({
        pubkey: 'f'.repeat(64),
        planId: 'basic',
        status: SubscriptionStatus.ACTIVE,
        currentPeriodStart: new Date(Date.now() - 10 * DAY),
        currentPeriodEnd: new Date(Date.now() + 20 * DAY),
        graceEndsAt: null,
        cancelAtPeriodEnd: false,
        createdAt: new Date(),
        updatedAt: new Date(),
        ...overrides,
      })

      beforeEach(() => {
        settings.payments.subscriptionPlans = [
          { id: 'basic', amount: 1000n, intervalSeconds: 2_592_000, graceSeconds: 259_200 },
        ]
        userRepositoryFindByPubkeyStub.resolves({ isAdmitted: true, balance: 0n })
        subscriptionFindByPubkeyStub = sandbox.stub()
        handler = new EventMessageHandler(
          webSocket,
          () => null,
          {} as any,
          userRepository,
          () => settings,
          {} as any,
          cacheStub,
          () => ({ hit: async () => ({ limited: false }) }),
          {} as any,
          { findByPubkey: subscriptionFindByPubkeyStub } as any,
        )
      })

      it('admits a user with an active subscription', async () => {
        subscriptionFindByPubkeyStub.resolves(subscription())

        await expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
      })

      it('admits an admitted user who has no subscription row, so enabling plans locks nobody out', async () => {
        subscriptionFindByPubkeyStub.resolves(undefined)

        await expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
      })

      it('admits a user in the grace period', async () => {
        subscriptionFindByPubkeyStub.resolves(
          subscription({
            status: SubscriptionStatus.PAST_DUE,
            currentPeriodEnd: new Date(Date.now() - DAY),
            graceEndsAt: new Date(Date.now() + DAY),
          }),
        )

        await expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
      })

      it('blocks an expired subscription and caches the block for 60s', async () => {
        subscriptionFindByPubkeyStub.resolves(subscription({ status: SubscriptionStatus.EXPIRED }))

        await expect((handler as any).isUserAdmitted(event)).to.eventually.equal('blocked: subscription expired')

        expect(cacheStub.setKey).to.have.been.calledWith(
          `${event.pubkey}:is-admitted`,
          CacheAdmissionState.BLOCKED_NOT_ADMITTED,
          60,
        )
      })

      it('admits a subscription that lapsed but is still within its grace, before the sweep has moved it on', async () => {
        subscriptionFindByPubkeyStub.resolves(
          subscription({
            currentPeriodEnd: new Date(Date.now() - 1000),
            graceEndsAt: new Date(Date.now() + 2 * DAY),
          }),
        )

        await expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
      })

      it('blocks a lapsed subscription before the sweep has moved it on', async () => {
        subscriptionFindByPubkeyStub.resolves(
          subscription({ currentPeriodEnd: new Date(Date.now() - 1000), graceEndsAt: null }),
        )

        await expect((handler as any).isUserAdmitted(event)).to.eventually.equal('blocked: subscription expired')
      })

      it('blocks a user who was never admitted, without looking at subscriptions', async () => {
        userRepositoryFindByPubkeyStub.resolves(undefined)

        await expect((handler as any).isUserAdmitted(event)).to.eventually.equal('blocked: pubkey not admitted')

        expect(subscriptionFindByPubkeyStub).not.to.have.been.called
      })

      it('caches admission no longer than the access lasts', async () => {
        subscriptionFindByPubkeyStub.resolves(subscription({ currentPeriodEnd: new Date(Date.now() + 40_000) }))

        await (handler as any).isUserAdmitted(event)

        const [, , ttl] = cacheStub.setKey.lastCall.args
        expect(ttl).to.be.within(39, 41)
      })

      it('caches the plan with the admission, so the rate limits need no second read', async () => {
        subscriptionFindByPubkeyStub.resolves(subscription())

        await (handler as any).isUserAdmitted(event)

        expect(cacheStub.setKey).to.have.been.calledWith(`${event.pubkey}:subscription-plan`, 'plan:basic', 300)
      })

      it('caches that a user admitted without a subscription has no plan', async () => {
        subscriptionFindByPubkeyStub.resolves(undefined)

        await (handler as any).isUserAdmitted(event)

        expect(cacheStub.setKey).to.have.been.calledWith(`${event.pubkey}:subscription-plan`, 'none', 60)
      })

      it('caches admission for the usual 300s when access lasts longer', async () => {
        subscriptionFindByPubkeyStub.resolves(subscription())

        await (handler as any).isUserAdmitted(event)

        expect(cacheStub.setKey).to.have.been.calledWith(`${event.pubkey}:is-admitted`, CacheAdmissionState.ADMITTED, 300)
      })

      it('uses the cache without reading subscriptions', async () => {
        cacheStub.getKey.resolves(CacheAdmissionState.ADMITTED)

        await expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined

        expect(subscriptionFindByPubkeyStub).not.to.have.been.called
      })

      it('gates on the plan when no admission fee is configured', async () => {
        settings.payments.feeSchedules.admission = []
        subscriptionFindByPubkeyStub.resolves(subscription({ status: SubscriptionStatus.EXPIRED }))

        await expect((handler as any).isUserAdmitted(event)).to.eventually.equal('blocked: subscription expired')
      })

      it('lets a pubkey whitelisted on the only admission fee through without a subscription', async () => {
        settings.payments.feeSchedules.admission[0].whitelists.pubkeys = [event.pubkey]
        subscriptionFindByPubkeyStub.resolves(subscription({ status: SubscriptionStatus.EXPIRED }))

        await expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
      })

      it('ignores subscriptions while payments are off', async () => {
        settings.payments.enabled = false
        subscriptionFindByPubkeyStub.resolves(subscription({ status: SubscriptionStatus.EXPIRED }))

        await expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined
      })

      it('ignores subscriptions when no plan is configured', async () => {
        settings.payments.subscriptionPlans = []
        subscriptionFindByPubkeyStub.resolves(subscription({ status: SubscriptionStatus.EXPIRED }))

        await expect((handler as any).isUserAdmitted(event)).to.eventually.be.undefined

        expect(subscriptionFindByPubkeyStub).not.to.have.been.called
      })
    })
  })

  describe('checkNip05Verification', () => {
    let settings: Settings
    let nip05VerificationRepository: any
    let getRelayPublicKeyStub: Sinon.SinonStub

    beforeEach(() => {
      settings = {
        info: {
          relay_url: 'relay_url',
        },
        nip05: {
          mode: 'enabled',
          verifyExpiration: 86400000,
          verifyUpdateFrequency: 3600000,
          maxConsecutiveFailures: 10,
          domainWhitelist: [],
          domainBlacklist: [],
        },
      } as any
      event = {
        content: 'hello',
        created_at: 1665546189,
        id: 'f'.repeat(64),
        kind: 1,
        pubkey: 'f'.repeat(64),
        sig: 'f'.repeat(128),
        tags: [],
      }
      nip05VerificationRepository = {
        findByPubkey: sandbox.stub(),
        upsert: sandbox.stub(),
        deleteByPubkey: sandbox.stub(),
        findPendingVerifications: sandbox.stub(),
      }
      getRelayPublicKeyStub = sandbox.stub(EventMessageHandler.prototype, 'getRelayPublicKey' as any)
      handler = new EventMessageHandler(
        {} as any,
        () => null,
        { hasActiveRequestToVanish: async () => false } as any,
        userRepository,
        () => settings,
        nip05VerificationRepository,
        { hasKey: async () => false, setKey: async () => true, getKey: async () => null } as any,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )
    })

    it('returns undefined if nip05 settings are not set', async () => {
      settings.nip05 = undefined

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })

    it('returns undefined if nip05 mode is disabled', async () => {
      settings.nip05.mode = 'disabled'

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })

    it('returns undefined if nip05 mode is passive', async () => {
      settings.nip05.mode = 'passive'

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })

    it('returns undefined for kind 0 events (SET_METADATA)', async () => {
      event.kind = 0

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })

    it('returns undefined if event pubkey equals relay public key', async () => {
      getRelayPublicKeyStub.returns(event.pubkey)

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })

    it('returns reason if no verification found for pubkey', async () => {
      nip05VerificationRepository.findByPubkey.resolves(undefined)

      return expect((handler as any).checkNip05Verification(event)).to.eventually.equal(
        'blocked: NIP-05 verification required',
      )
    })

    it('returns reason if verification exists but has no lastVerifiedAt', async () => {
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: false,
        lastVerifiedAt: null,
        domain: 'example.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.equal(
        'blocked: NIP-05 verification required',
      )
    })

    it('treats isVerified=true with null lastVerifiedAt as unverified (historical/bad data)', async () => {
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: true,
        lastVerifiedAt: null,
        domain: 'example.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.equal(
        'blocked: NIP-05 verification required',
      )
    })

    it('returns reason if verification is expired', async () => {
      const expired = new Date(Date.now() - 86400001)
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: true,
        lastVerifiedAt: expired,
        domain: 'example.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.equal(
        'blocked: NIP-05 verification expired',
      )
    })

    it('returns undefined if verification is valid and not expired', async () => {
      const recent = new Date(Date.now() - 1000)
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: true,
        lastVerifiedAt: recent,
        domain: 'example.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })

    it('allows author when lastVerifiedAt is recent even if isVerified is false (transient re-check failure)', async () => {
      const recent = new Date(Date.now() - 1000)
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: false,
        lastVerifiedAt: recent,
        domain: 'example.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })

    it('returns reason if domain is blacklisted', async () => {
      settings.nip05.domainBlacklist = ['spam.com']
      const recent = new Date(Date.now() - 1000)
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: true,
        lastVerifiedAt: recent,
        domain: 'spam.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.equal(
        'blocked: NIP-05 domain not allowed',
      )
    })

    it('returns reason if domain is not in whitelist', async () => {
      settings.nip05.domainWhitelist = ['allowed.com']
      const recent = new Date(Date.now() - 1000)
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: true,
        lastVerifiedAt: recent,
        domain: 'other.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.equal(
        'blocked: NIP-05 domain not allowed',
      )
    })

    it('returns undefined if domain is in whitelist', async () => {
      settings.nip05.domainWhitelist = ['allowed.com']
      const recent = new Date(Date.now() - 1000)
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: true,
        lastVerifiedAt: recent,
        domain: 'allowed.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })
  })

  describe('addExpirationMetadata', () => {
    beforeEach(() => {
      handler = new EventMessageHandler(
        {} as any,
        () => null,
        {} as any,
        userRepository,
        () =>
          ({
            info: { relay_url: 'relay_url' },
          }) as any,
        {} as any,
        { hasKey: async () => false, setKey: async () => true } as any,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )
    })

    it('adds expiration metadata when expiration tag is present', () => {
      const expiringEvent: Event = {
        ...event,
        tags: [[EventTags.Expiration, '1665547000']],
      }

      const enriched = (handler as any).addExpirationMetadata(expiringEvent)

      expect((enriched as any)[EventExpirationTimeMetadataKey]).to.equal(1665547000)
    })
  })

  describe('processNip05MetadataIfCurrent', () => {
    let settings: Settings
    let findStoredReplaceable: Sinon.SinonStub
    let processStub: Sinon.SinonStub

    const storedProfile = (createdAt: number, id: string) => ({
      event_id: Buffer.from(id, 'hex'),
      event_created_at: createdAt,
    })

    beforeEach(() => {
      settings = {
        info: { relay_url: 'relay_url' },
        nip05: { mode: 'enabled', verifyExpiration: 86400000, domainWhitelist: [], domainBlacklist: [] },
      } as any
      findStoredReplaceable = sandbox.stub().resolves([])
      handler = new EventMessageHandler(
        {} as any,
        () => null,
        { findStoredReplaceable } as any,
        userRepository,
        () => settings,
        {} as any,
        {} as any,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )
      processStub = sandbox.stub(handler as any, 'processNip05Metadata')
      event.kind = EventKinds.SET_METADATA
      event.created_at = 1000
      event.id = '5'.repeat(64)
    })

    it('processes a profile that is the author\'s current one', async () => {
      findStoredReplaceable.resolves([storedProfile(1000, event.id)])

      await (handler as any).processNip05MetadataIfCurrent(event)

      expect(processStub).to.have.been.calledOnceWithExactly(event)
      expect(findStoredReplaceable).to.have.been.calledOnceWithExactly(event.pubkey, EventKinds.SET_METADATA)
    })

    it('processes a profile when none is stored', async () => {
      await (handler as any).processNip05MetadataIfCurrent(event)

      expect(processStub).to.have.been.calledOnce
    })

    it('ignores an older profile that a newer stored profile has replaced', async () => {
      findStoredReplaceable.resolves([storedProfile(2000, 'a'.repeat(64))])

      await (handler as any).processNip05MetadataIfCurrent(event)

      expect(processStub).not.to.have.been.called
    })

    it('ignores a profile that lost the tie on created_at to a stored profile with a lower id', async () => {
      findStoredReplaceable.resolves([storedProfile(1000, '1'.repeat(64))])

      await (handler as any).processNip05MetadataIfCurrent(event)

      expect(processStub).not.to.have.been.called
    })

    it('processes a profile that wins the tie on created_at against a stored profile with a higher id', async () => {
      findStoredReplaceable.resolves([storedProfile(1000, '9'.repeat(64))])

      await (handler as any).processNip05MetadataIfCurrent(event)

      expect(processStub).to.have.been.calledOnce
    })

    it('processes a profile when the stored one is older, as with a replica that has not caught up', async () => {
      findStoredReplaceable.resolves([storedProfile(500, 'a'.repeat(64))])

      await (handler as any).processNip05MetadataIfCurrent(event)

      expect(processStub).to.have.been.calledOnce
    })

    it('processes the profile when the check fails', async () => {
      findStoredReplaceable.rejects(new Error('db down'))

      await (handler as any).processNip05MetadataIfCurrent(event)

      expect(processStub).to.have.been.calledOnce
    })

    it('does not look anything up for other kinds', async () => {
      event.kind = EventKinds.TEXT_NOTE

      await (handler as any).processNip05MetadataIfCurrent(event)

      expect(findStoredReplaceable).not.to.have.been.called
      expect(processStub).to.have.been.calledOnce
    })

    it('does not look anything up when NIP-05 is disabled', async () => {
      settings.nip05.mode = 'disabled'

      await (handler as any).processNip05MetadataIfCurrent(event)

      expect(findStoredReplaceable).not.to.have.been.called
    })
  })

  describe('processNip05Metadata', () => {
    let settings: Settings
    let nip05VerificationRepository: any
    let verifyStub: Sinon.SinonStub

    beforeEach(() => {
      settings = {
        info: {
          relay_url: 'relay_url',
        },
        nip05: {
          mode: 'enabled',
          verifyExpiration: 86400000,
          verifyUpdateFrequency: 3600000,
          maxConsecutiveFailures: 10,
          domainWhitelist: [],
          domainBlacklist: [],
        },
      } as any
      nip05VerificationRepository = {
        findByPubkey: sandbox.stub(),
        upsert: sandbox.stub().resolves(1),
        deleteByPubkey: sandbox.stub().resolves(1),
        findPendingVerifications: sandbox.stub(),
      }
      verifyStub = sandbox.stub(nip05Utils, 'verifyNip05Identifier')
      handler = new EventMessageHandler(
        {} as any,
        () => null,
        { hasActiveRequestToVanish: async () => false } as any,
        userRepository,
        () => settings,
        nip05VerificationRepository,
        { hasKey: async () => false, setKey: async () => true, getKey: async () => null } as any,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )
    })

    it('does nothing when nip05 settings are undefined', async () => {
      settings.nip05 = undefined
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).not.to.have.been.called
    })

    it('does nothing when nip05 mode is disabled', async () => {
      settings.nip05.mode = 'disabled'
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).not.to.have.been.called
    })

    it('does nothing for non-kind-0 events', async () => {
      event.kind = EventKinds.TEXT_NOTE
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).not.to.have.been.called
    })

    it('deletes verification when kind-0 has no nip05 in content', async () => {
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ name: 'alice' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(nip05VerificationRepository.deleteByPubkey).to.have.been.calledOnceWithExactly(event.pubkey)
      expect(verifyStub).not.to.have.been.called
    })

    it('ignores delete errors when kind-0 has no nip05 in content', async () => {
      nip05VerificationRepository.deleteByPubkey.rejects(new Error('db down'))
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ name: 'alice' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(nip05VerificationRepository.deleteByPubkey).to.have.been.calledOnceWithExactly(event.pubkey)
      expect(verifyStub).not.to.have.been.called
    })

    it('does nothing when nip05 identifier is unparseable', async () => {
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'invalid-no-at-sign' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).not.to.have.been.called
      expect(nip05VerificationRepository.deleteByPubkey).not.to.have.been.called
    })

    it('does nothing when domain is not allowed', async () => {
      settings.nip05.domainBlacklist = ['blocked.com']
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@blocked.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).not.to.have.been.called
    })

    it('verifies and upserts on successful verification', async () => {
      nip05VerificationRepository.findByPubkey.resolves(undefined)
      verifyStub.resolves({ status: 'verified' })
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).to.have.been.calledOnceWithExactly('alice@example.com', event.pubkey)
      expect(nip05VerificationRepository.upsert).to.have.been.calledOnce

      const upsertArg = nip05VerificationRepository.upsert.firstCall.args[0]
      expect(upsertArg.pubkey).to.equal(event.pubkey)
      expect(upsertArg.nip05).to.equal('alice@example.com')
      expect(upsertArg.domain).to.equal('example.com')
      expect(upsertArg.isVerified).to.be.true
      expect(upsertArg.failureCount).to.equal(0)
      expect(upsertArg.lastVerifiedAt).to.be.an.instanceOf(Date)
    })

    it('upserts with unverified state and nulls lastVerifiedAt on definitive mismatch', async () => {
      nip05VerificationRepository.findByPubkey.resolves(undefined)
      verifyStub.resolves({ status: 'mismatch' })
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).to.have.been.calledOnce
      expect(nip05VerificationRepository.upsert).to.have.been.calledOnce

      const upsertArg = nip05VerificationRepository.upsert.firstCall.args[0]
      expect(upsertArg.isVerified).to.be.false
      expect(upsertArg.failureCount).to.equal(1)
      expect(upsertArg.lastVerifiedAt).to.be.null
    })

    it('increments failureCount from existing row on definitive mismatch', async () => {
      const priorVerifiedAt = new Date(Date.now() - 1000)
      nip05VerificationRepository.findByPubkey.resolves({
        pubkey: event.pubkey,
        nip05: 'alice@example.com',
        domain: 'example.com',
        isVerified: true,
        lastVerifiedAt: priorVerifiedAt,
        lastCheckedAt: priorVerifiedAt,
        failureCount: 2,
        createdAt: priorVerifiedAt,
        updatedAt: priorVerifiedAt,
      })
      verifyStub.resolves({ status: 'mismatch' })
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      const upsertArg = nip05VerificationRepository.upsert.firstCall.args[0]
      expect(upsertArg.failureCount).to.equal(3)
      expect(upsertArg.isVerified).to.be.false
      expect(upsertArg.lastVerifiedAt).to.be.null
    })

    it('preserves prior isVerified/lastVerifiedAt on transient error', async () => {
      const priorVerifiedAt = new Date(Date.now() - 1000)
      nip05VerificationRepository.findByPubkey.resolves({
        pubkey: event.pubkey,
        nip05: 'alice@example.com',
        domain: 'example.com',
        isVerified: true,
        lastVerifiedAt: priorVerifiedAt,
        lastCheckedAt: priorVerifiedAt,
        failureCount: 1,
        createdAt: priorVerifiedAt,
        updatedAt: priorVerifiedAt,
      })
      verifyStub.resolves({ status: 'error', reason: 'ETIMEDOUT' })
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      const upsertArg = nip05VerificationRepository.upsert.firstCall.args[0]
      expect(upsertArg.isVerified).to.be.true
      expect(upsertArg.lastVerifiedAt).to.equal(priorVerifiedAt)
      expect(upsertArg.failureCount).to.equal(2)
      expect(upsertArg.lastCheckedAt).to.be.an.instanceOf(Date)
    })

    describe('on a transient error when the identifier changed', () => {
      const priorVerifiedAt = new Date(Date.now() - 1000)
      const priorRow = () => ({
        pubkey: event.pubkey,
        nip05: 'alice@example.com',
        domain: 'example.com',
        isVerified: true,
        lastVerifiedAt: priorVerifiedAt,
        lastCheckedAt: priorVerifiedAt,
        failureCount: 1,
        createdAt: priorVerifiedAt,
        updatedAt: priorVerifiedAt,
      })

      const run = async (nip05: string) => {
        nip05VerificationRepository.findByPubkey.resolves(priorRow())
        verifyStub.resolves({ status: 'error', reason: 'ETIMEDOUT' })
        event.kind = EventKinds.SET_METADATA
        event.content = JSON.stringify({ nip05 })

        ;(handler as any).processNip05Metadata(event)
        await new Promise((resolve) => setImmediate(resolve))

        return nip05VerificationRepository.upsert.firstCall.args[0]
      }

      it('does not give a new domain the earlier verification', async () => {
        const upsertArg = await run('alice@other.example')

        expect(upsertArg.nip05).to.equal('alice@other.example')
        expect(upsertArg.domain).to.equal('other.example')
        expect(upsertArg.isVerified).to.be.false
        expect(upsertArg.lastVerifiedAt).to.be.null
        expect(upsertArg.failureCount).to.equal(2)
      })

      it('does not give a new local part on the same domain the earlier verification', async () => {
        const upsertArg = await run('bob@example.com')

        expect(upsertArg.isVerified).to.be.false
        expect(upsertArg.lastVerifiedAt).to.be.null
      })

      it('still keeps the verification when only the letter case differs', async () => {
        const upsertArg = await run('Alice@Example.com')

        expect(upsertArg.isVerified).to.be.true
        expect(upsertArg.lastVerifiedAt).to.equal(priorVerifiedAt)
      })

      it('starts unverified when there was no earlier row', async () => {
        nip05VerificationRepository.findByPubkey.resolves(undefined)
        verifyStub.resolves({ status: 'error', reason: 'ETIMEDOUT' })
        event.kind = EventKinds.SET_METADATA
        event.content = JSON.stringify({ nip05: 'alice@example.com' })

        ;(handler as any).processNip05Metadata(event)
        await new Promise((resolve) => setImmediate(resolve))

        const upsertArg = nip05VerificationRepository.upsert.firstCall.args[0]
        expect(upsertArg.isVerified).to.be.false
        expect(upsertArg.lastVerifiedAt).to.be.null
      })
    })

    it('handles verification errors gracefully (thrown by verifier)', async () => {
      nip05VerificationRepository.findByPubkey.resolves(undefined)
      verifyStub.rejects(new Error('network error'))
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(nip05VerificationRepository.upsert).not.to.have.been.called
    })

    it('works correctly in passive mode', async () => {
      settings.nip05.mode = 'passive'
      nip05VerificationRepository.findByPubkey.resolves(undefined)
      verifyStub.resolves({ status: 'verified' })
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).to.have.been.calledOnce
      expect(nip05VerificationRepository.upsert).to.have.been.calledOnce
    })
  })

  describe('checkNip05Verification', () => {
    let settings: Settings
    let nip05VerificationRepository: any
    let getRelayPublicKeyStub: Sinon.SinonStub

    beforeEach(() => {
      settings = {
        info: {
          relay_url: 'relay_url',
        },
        nip05: {
          mode: 'enabled',
          verifyExpiration: 86400000,
          verifyUpdateFrequency: 3600000,
          maxConsecutiveFailures: 10,
          domainWhitelist: [],
          domainBlacklist: [],
        },
      } as any
      event = {
        content: 'hello',
        created_at: 1665546189,
        id: 'f'.repeat(64),
        kind: 1,
        pubkey: 'f'.repeat(64),
        sig: 'f'.repeat(128),
        tags: [],
      }
      nip05VerificationRepository = {
        findByPubkey: sandbox.stub(),
        upsert: sandbox.stub(),
        deleteByPubkey: sandbox.stub(),
        findPendingVerifications: sandbox.stub(),
      }
      getRelayPublicKeyStub = sandbox.stub(EventMessageHandler.prototype, 'getRelayPublicKey' as any)
      handler = new EventMessageHandler(
        {} as any,
        () => null,
        { hasActiveRequestToVanish: async () => false } as any,
        userRepository,
        () => settings,
        nip05VerificationRepository,
        { hasKey: async () => false, setKey: async () => true, getKey: async () => null } as any,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )
    })

    it('returns undefined if nip05 settings are not set', async () => {
      settings.nip05 = undefined

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })

    it('returns undefined if nip05 mode is disabled', async () => {
      settings.nip05.mode = 'disabled'

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })

    it('returns undefined if nip05 mode is passive', async () => {
      settings.nip05.mode = 'passive'

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })

    it('returns undefined for kind 0 events (SET_METADATA)', async () => {
      event.kind = 0

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })

    it('returns undefined if event pubkey equals relay public key', async () => {
      getRelayPublicKeyStub.returns(event.pubkey)

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })

    it('returns reason if no verification found for pubkey', async () => {
      nip05VerificationRepository.findByPubkey.resolves(undefined)

      return expect((handler as any).checkNip05Verification(event)).to.eventually.equal(
        'blocked: NIP-05 verification required',
      )
    })

    it('returns reason if verification exists but has no lastVerifiedAt', async () => {
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: false,
        lastVerifiedAt: null,
        domain: 'example.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.equal(
        'blocked: NIP-05 verification required',
      )
    })

    it('treats isVerified=true with null lastVerifiedAt as unverified (historical/bad data)', async () => {
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: true,
        lastVerifiedAt: null,
        domain: 'example.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.equal(
        'blocked: NIP-05 verification required',
      )
    })

    it('returns reason if verification is expired', async () => {
      const expired = new Date(Date.now() - 86400001)
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: true,
        lastVerifiedAt: expired,
        domain: 'example.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.equal(
        'blocked: NIP-05 verification expired',
      )
    })

    it('returns undefined if verification is valid and not expired', async () => {
      const recent = new Date(Date.now() - 1000)
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: true,
        lastVerifiedAt: recent,
        domain: 'example.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })

    it('allows author when lastVerifiedAt is recent even if isVerified is false (transient re-check failure)', async () => {
      const recent = new Date(Date.now() - 1000)
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: false,
        lastVerifiedAt: recent,
        domain: 'example.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })

    it('returns reason if domain is blacklisted', async () => {
      settings.nip05.domainBlacklist = ['spam.com']
      const recent = new Date(Date.now() - 1000)
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: true,
        lastVerifiedAt: recent,
        domain: 'spam.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.equal(
        'blocked: NIP-05 domain not allowed',
      )
    })

    it('returns reason if domain is not in whitelist', async () => {
      settings.nip05.domainWhitelist = ['allowed.com']
      const recent = new Date(Date.now() - 1000)
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: true,
        lastVerifiedAt: recent,
        domain: 'other.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.equal(
        'blocked: NIP-05 domain not allowed',
      )
    })

    it('returns undefined if domain is in whitelist', async () => {
      settings.nip05.domainWhitelist = ['allowed.com']
      const recent = new Date(Date.now() - 1000)
      nip05VerificationRepository.findByPubkey.resolves({
        isVerified: true,
        lastVerifiedAt: recent,
        domain: 'allowed.com',
      })

      return expect((handler as any).checkNip05Verification(event)).to.eventually.be.undefined
    })
  })

  describe('processNip05Metadata', () => {
    let settings: Settings
    let nip05VerificationRepository: any
    let verifyStub: Sinon.SinonStub

    beforeEach(() => {
      settings = {
        info: {
          relay_url: 'relay_url',
        },
        nip05: {
          mode: 'enabled',
          verifyExpiration: 86400000,
          verifyUpdateFrequency: 3600000,
          maxConsecutiveFailures: 10,
          domainWhitelist: [],
          domainBlacklist: [],
        },
      } as any
      nip05VerificationRepository = {
        findByPubkey: sandbox.stub(),
        upsert: sandbox.stub().resolves(1),
        deleteByPubkey: sandbox.stub().resolves(1),
        findPendingVerifications: sandbox.stub(),
      }
      verifyStub = sandbox.stub(nip05Utils, 'verifyNip05Identifier')
      handler = new EventMessageHandler(
        {} as any,
        () => null,
        { hasActiveRequestToVanish: async () => false } as any,
        userRepository,
        () => settings,
        nip05VerificationRepository,
        { hasKey: async () => false, setKey: async () => true, getKey: async () => null } as any,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )
    })

    it('does nothing when nip05 settings are undefined', async () => {
      settings.nip05 = undefined
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).not.to.have.been.called
    })

    it('does nothing when nip05 mode is disabled', async () => {
      settings.nip05.mode = 'disabled'
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).not.to.have.been.called
    })

    it('does nothing for non-kind-0 events', async () => {
      event.kind = EventKinds.TEXT_NOTE
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).not.to.have.been.called
    })

    it('deletes verification when kind-0 has no nip05 in content', async () => {
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ name: 'alice' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(nip05VerificationRepository.deleteByPubkey).to.have.been.calledOnceWithExactly(event.pubkey)
      expect(verifyStub).not.to.have.been.called
    })

    it('does nothing when nip05 identifier is unparseable', async () => {
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'invalid-no-at-sign' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).not.to.have.been.called
      expect(nip05VerificationRepository.deleteByPubkey).not.to.have.been.called
    })

    it('does nothing when domain is not allowed', async () => {
      settings.nip05.domainBlacklist = ['blocked.com']
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@blocked.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).not.to.have.been.called
    })

    it('verifies and upserts on successful verification', async () => {
      nip05VerificationRepository.findByPubkey.resolves(undefined)
      verifyStub.resolves({ status: 'verified' })
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).to.have.been.calledOnceWithExactly('alice@example.com', event.pubkey)
      expect(nip05VerificationRepository.upsert).to.have.been.calledOnce

      const upsertArg = nip05VerificationRepository.upsert.firstCall.args[0]
      expect(upsertArg.pubkey).to.equal(event.pubkey)
      expect(upsertArg.nip05).to.equal('alice@example.com')
      expect(upsertArg.domain).to.equal('example.com')
      expect(upsertArg.isVerified).to.be.true
      expect(upsertArg.failureCount).to.equal(0)
      expect(upsertArg.lastVerifiedAt).to.be.an.instanceOf(Date)
    })

    it('upserts with unverified state and nulls lastVerifiedAt on definitive mismatch', async () => {
      nip05VerificationRepository.findByPubkey.resolves(undefined)
      verifyStub.resolves({ status: 'mismatch' })
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).to.have.been.calledOnce
      expect(nip05VerificationRepository.upsert).to.have.been.calledOnce

      const upsertArg = nip05VerificationRepository.upsert.firstCall.args[0]
      expect(upsertArg.isVerified).to.be.false
      expect(upsertArg.failureCount).to.equal(1)
      expect(upsertArg.lastVerifiedAt).to.be.null
    })

    it('increments failureCount from existing row on definitive mismatch', async () => {
      const priorVerifiedAt = new Date(Date.now() - 1000)
      nip05VerificationRepository.findByPubkey.resolves({
        pubkey: event.pubkey,
        nip05: 'alice@example.com',
        domain: 'example.com',
        isVerified: true,
        lastVerifiedAt: priorVerifiedAt,
        lastCheckedAt: priorVerifiedAt,
        failureCount: 2,
        createdAt: priorVerifiedAt,
        updatedAt: priorVerifiedAt,
      })
      verifyStub.resolves({ status: 'mismatch' })
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      const upsertArg = nip05VerificationRepository.upsert.firstCall.args[0]
      expect(upsertArg.failureCount).to.equal(3)
      expect(upsertArg.isVerified).to.be.false
      expect(upsertArg.lastVerifiedAt).to.be.null
    })

    it('preserves prior isVerified/lastVerifiedAt on transient error', async () => {
      const priorVerifiedAt = new Date(Date.now() - 1000)
      nip05VerificationRepository.findByPubkey.resolves({
        pubkey: event.pubkey,
        nip05: 'alice@example.com',
        domain: 'example.com',
        isVerified: true,
        lastVerifiedAt: priorVerifiedAt,
        lastCheckedAt: priorVerifiedAt,
        failureCount: 1,
        createdAt: priorVerifiedAt,
        updatedAt: priorVerifiedAt,
      })
      verifyStub.resolves({ status: 'error', reason: 'ETIMEDOUT' })
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      const upsertArg = nip05VerificationRepository.upsert.firstCall.args[0]
      expect(upsertArg.isVerified).to.be.true
      expect(upsertArg.lastVerifiedAt).to.equal(priorVerifiedAt)
      expect(upsertArg.failureCount).to.equal(2)
      expect(upsertArg.lastCheckedAt).to.be.an.instanceOf(Date)
    })

    it('handles verification errors gracefully (thrown by verifier)', async () => {
      nip05VerificationRepository.findByPubkey.resolves(undefined)
      verifyStub.rejects(new Error('network error'))
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(nip05VerificationRepository.upsert).not.to.have.been.called
    })

    it('works correctly in passive mode', async () => {
      settings.nip05.mode = 'passive'
      nip05VerificationRepository.findByPubkey.resolves(undefined)
      verifyStub.resolves({ status: 'verified' })
      event.kind = EventKinds.SET_METADATA
      event.content = JSON.stringify({ nip05: 'alice@example.com' })

      ;(handler as any).processNip05Metadata(event)
      await new Promise((resolve) => setImmediate(resolve))

      expect(verifyStub).to.have.been.calledOnce
      expect(nip05VerificationRepository.upsert).to.have.been.calledOnce
    })
  })

  describe('isAuthenticationRequired', () => {
    it('returns undefined when authRequired is disabled', () => {
      handler = new EventMessageHandler(
        { getAuthenticatedPubkeys: () => new Set() } as any,
        () => null,
        {} as any,
        userRepository,
        () => ({ info: { relay_url: 'relay_url' }, nip42: { authRequired: false } }) as any,
        {} as any,
        { hasKey: async () => false, setKey: async () => true } as any,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )

      expect((handler as any).isAuthenticationRequired(event)).to.be.undefined
    })

    it('returns auth-required when enabled and the author is not authenticated', () => {
      handler = new EventMessageHandler(
        { getAuthenticatedPubkeys: () => new Set() } as any,
        () => null,
        {} as any,
        userRepository,
        () => ({ info: { relay_url: 'relay_url' }, nip42: { authRequired: true } }) as any,
        {} as any,
        { hasKey: async () => false, setKey: async () => true } as any,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )

      expect((handler as any).isAuthenticationRequired(event)).to.equal(
        'auth-required: authentication is required to publish events',
      )
    })

    it('returns undefined when enabled and the author is authenticated', () => {
      handler = new EventMessageHandler(
        { getAuthenticatedPubkeys: () => new Set([event.pubkey]) } as any,
        () => null,
        {} as any,
        userRepository,
        () => ({ info: { relay_url: 'relay_url' }, nip42: { authRequired: true } }) as any,
        {} as any,
        { hasKey: async () => false, setKey: async () => true } as any,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )

      expect((handler as any).isAuthenticationRequired(event)).to.be.undefined
    })
  })

  describe('isProtectedEventBlocked', () => {
    const PRIVKEY = '0000000000000000000000000000000000000000000000000000000000000001'

    beforeEach(() => {
      handler = new EventMessageHandler(
        { getAuthenticatedPubkeys: () => new Set() } as any,
        () => null,
        {} as any,
        userRepository,
        () =>
          ({
            info: { relay_url: 'relay_url' },
          }) as any,
        {} as any,
        { hasKey: async () => false, setKey: async () => true } as any,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )
    })

    const createValidEmbeddedEvent = async (tags: string[][]): Promise<Event> => {
      const unsigned = await identifyEvent({
        pubkey: '0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798'.slice(2),
        created_at: 1000,
        kind: 1,
        tags: tags as any,
        content: 'test content',
      })
      return signEvent(PRIVKEY)(unsigned)
    }

    it('returns reason if event has a protected tag and user is not authenticated', async () => {
      event.tags = [['-']] as any
      expect(await (handler as any).isProtectedEventBlocked(event)).to.equal(
        'auth-required: this event may only be published by its author',
      )
    })

    it('returns undefined if event has a protected tag and user is authenticated', async () => {
      event.tags = [['-']] as any
      handler = new EventMessageHandler(
        { getAuthenticatedPubkeys: () => new Set([event.pubkey]) } as any,
        () => null,
        {} as any,
        userRepository,
        () => ({ info: { relay_url: 'relay_url' } }) as any,
        {} as any,
        { hasKey: async () => false, setKey: async () => true } as any,
        () => ({ hit: async () => ({ limited: false }) }),
        {} as any,
      )
      expect(await (handler as any).isProtectedEventBlocked(event)).to.be.undefined
    })

    it('returns undefined if event has no protected tag', async () => {
      event.tags = [['e', 'abc']]
      expect(await (handler as any).isProtectedEventBlocked(event)).to.be.undefined
    })

    it('returns undefined if event has no tags', async () => {
      event.tags = []
      expect(await (handler as any).isProtectedEventBlocked(event)).to.be.undefined
    })

    it('returns reason if kind 6 repost embeds a valid protected event', async () => {
      const embedded = await createValidEmbeddedEvent([['-']])
      event.kind = EventKinds.REPOST
      event.content = JSON.stringify(embedded)
      event.tags = []
      expect(await (handler as any).isProtectedEventBlocked(event)).to.equal(
        'blocked: reposts must not embed protected events',
      )
    })

    it('returns reason if kind 6 repost embeds a repost that embeds a valid protected event (nested)', async () => {
      const protectedEvent = await createValidEmbeddedEvent([['-']])
      const middleRepost = await identifyEvent({
        pubkey: '0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798'.slice(2),
        created_at: 1000,
        kind: EventKinds.GENERIC_REPOST,
        tags: [],
        content: JSON.stringify(protectedEvent),
      })
      const signedMiddleRepost = await signEvent(PRIVKEY)(middleRepost)
      
      event.kind = EventKinds.REPOST
      event.content = JSON.stringify(signedMiddleRepost)
      event.tags = []
      expect(await (handler as any).isProtectedEventBlocked(event)).to.equal(
        'blocked: reposts must not embed protected events',
      )
    })

    it('returns undefined if kind 6 repost embeds a valid non-protected event', async () => {
      const embedded = await createValidEmbeddedEvent([])
      event.kind = EventKinds.REPOST
      event.content = JSON.stringify(embedded)
      event.tags = []
      expect(await (handler as any).isProtectedEventBlocked(event)).to.be.undefined
    })

    it('returns undefined if embedded event has invalid id/sig (forged protected tag)', async () => {
      event.kind = EventKinds.REPOST
      event.content = JSON.stringify({
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        kind: 1,
        tags: [['-']],
        content: 'secret',
        sig: 'c'.repeat(128),
        created_at: 1000,
      })
      event.tags = []
      expect(await (handler as any).isProtectedEventBlocked(event)).to.be.undefined
    })

    it('returns undefined if kind 6 repost has empty content', async () => {
      event.kind = EventKinds.REPOST
      event.content = ''
      event.tags = []
      expect(await (handler as any).isProtectedEventBlocked(event)).to.be.undefined
    })

    it('returns undefined if kind 6 repost has invalid JSON content', async () => {
      event.kind = EventKinds.REPOST
      event.content = 'not json'
      event.tags = []
      expect(await (handler as any).isProtectedEventBlocked(event)).to.be.undefined
    })

    it('returns undefined for non-repost event kinds with JSON content', async () => {
      event.kind = EventKinds.TEXT_NOTE
      event.content = JSON.stringify({ tags: [['-']] })
      event.tags = []
      expect(await (handler as any).isProtectedEventBlocked(event)).to.be.undefined
    })

    it('rejects on the outer protected tag before checking embedded repost content', async () => {
      event.kind = EventKinds.REPOST
      event.content = JSON.stringify({
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        kind: 1,
        tags: [['-']],
        content: 'secret',
        sig: 'c'.repeat(128),
        created_at: 1000,
      })
      event.tags = [['-']] as any
      expect(await (handler as any).isProtectedEventBlocked(event)).to.equal(
        'auth-required: this event may only be published by its author',
      )
    })

    it('returns undefined if kind 6 repost has non-array embedded tags', async () => {
      event.kind = EventKinds.REPOST
      event.content = JSON.stringify({ tags: 'not-an-array' })
      event.tags = []
      expect(await (handler as any).isProtectedEventBlocked(event)).to.be.undefined
    })
  })
})
