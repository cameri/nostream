import chai from 'chai'

import { WebSocketServerAdapterEvent } from '../../../src/constants/adapter'
import {
  getRelayBroadcastStreamKey,
  getRelayBroadcastStreamMaxLen,
  isRelayBroadcastMessage,
} from '../../../src/utils/relay-broadcast-message'

const { expect } = chai

describe('relay-broadcast-message', () => {
  it('detects cluster broadcast messages', () => {
    expect(
      isRelayBroadcastMessage({
        eventName: WebSocketServerAdapterEvent.Broadcast,
        event: { id: '00'.repeat(32) },
      }),
    ).to.equal(true)

    expect(isRelayBroadcastMessage({ eventName: 'other' })).to.equal(false)
  })

  it('defaults stream maxlen when env is unset', () => {
    const previous = process.env.RELAY_BROADCAST_STREAM_MAXLEN
    delete process.env.RELAY_BROADCAST_STREAM_MAXLEN
    expect(getRelayBroadcastStreamMaxLen()).to.equal(50_000)
    if (previous !== undefined) {
      process.env.RELAY_BROADCAST_STREAM_MAXLEN = previous
    }
  })

  describe('getRelayBroadcastStreamKey', () => {
    const saved: Record<string, string | undefined> = {}

    beforeEach(() => {
      for (const name of ['RELAY_BROADCAST_STREAM_KEY', 'REDIS_KEY_PREFIX']) {
        saved[name] = process.env[name]
        delete process.env[name]
      }
    })

    afterEach(() => {
      for (const [name, value] of Object.entries(saved)) {
        if (value === undefined) {
          delete process.env[name]
        } else {
          process.env[name] = value
        }
      }
    })

    it('defaults to nostream:relay:broadcast', () => {
      expect(getRelayBroadcastStreamKey()).to.equal('nostream:relay:broadcast')
    })

    it('puts REDIS_KEY_PREFIX in front of the default and of RELAY_BROADCAST_STREAM_KEY', () => {
      process.env.REDIS_KEY_PREFIX = 'relay-a:'
      expect(getRelayBroadcastStreamKey()).to.equal('relay-a:nostream:relay:broadcast')

      process.env.RELAY_BROADCAST_STREAM_KEY = 'fanout'
      expect(getRelayBroadcastStreamKey()).to.equal('relay-a:fanout')
    })
  })
})
