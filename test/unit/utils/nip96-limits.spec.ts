import { expect } from 'chai'

import {
  getNip96MaxFileSizeBytes,
  getNip96StoragePath,
  isContentTypeAllowed,
  isContentTypePattern,
  isWithinQuota,
} from '../../../src/utils/nip96-limits'

describe('nip96 limits', () => {
  describe('isContentTypePattern', () => {
    it('accepts type/subtype and type/*', () => {
      for (const value of ['image/png', 'image/*', 'application/vnd.api+json', 'audio/x-wav']) {
        expect(isContentTypePattern(value), value).to.equal(true)
      }
    })

    it('accepts upper case, which is matched without regard to case', () => {
      for (const value of ['IMAGE/*', 'Image/PNG']) {
        expect(isContentTypePattern(value), value).to.equal(true)
      }
    })

    it('refuses anything else', () => {
      for (const value of ['image', '*/*', '*', '/png', 'image/', 'image/png/extra', 'image /png', '', 3, null]) {
        expect(isContentTypePattern(value), String(value)).to.equal(false)
      }
    })
  })

  describe('isContentTypeAllowed', () => {
    it('allows an exact type and a type under a wildcard', () => {
      expect(isContentTypeAllowed('image/png', ['image/png'])).to.equal(true)
      expect(isContentTypeAllowed('image/webp', ['image/*'])).to.equal(true)
    })

    it('refuses a type that is not listed', () => {
      expect(isContentTypeAllowed('text/html', ['image/*', 'video/*'])).to.equal(false)
      expect(isContentTypeAllowed('image/png', [])).to.equal(false)
      expect(isContentTypeAllowed('application/imagex', ['image/*'])).to.equal(false)
    })

    it('ignores case and parameters', () => {
      expect(isContentTypeAllowed('IMAGE/PNG; charset=binary', ['image/png'])).to.equal(true)
      expect(isContentTypeAllowed('image/png', ['IMAGE/*'])).to.equal(true)
    })

    it('refuses a content type that is not one, or is a wildcard', () => {
      expect(isContentTypeAllowed('image', ['image/*'])).to.equal(false)
      expect(isContentTypeAllowed('image/*', ['image/*'])).to.equal(false)
      expect(isContentTypeAllowed('', ['image/*'])).to.equal(false)
    })
  })

  describe('isWithinQuota', () => {
    it('has no limit when the quota is 0', () => {
      expect(isWithinQuota(1_000_000, 1_000_000, 0)).to.equal(true)
    })

    it('allows what fits, up to the quota itself', () => {
      expect(isWithinQuota(60, 40, 100)).to.equal(true)
      expect(isWithinQuota(60, 41, 100)).to.equal(false)
      expect(isWithinQuota(0, 101, 100)).to.equal(false)
    })
  })

  describe('settings', () => {
    it('reads the storage path, or falls back to a files directory in the configuration directory', () => {
      const previous = process.env.NOSTR_CONFIG_DIR
      process.env.NOSTR_CONFIG_DIR = '/srv/nostr'
      try {
        expect(getNip96StoragePath({ nip96: { storage: { path: '/data/files' } } } as any)).to.equal('/data/files')
        expect(getNip96StoragePath({ nip96: { storage: { path: '' } } } as any)).to.equal('/srv/nostr/files')
        expect(getNip96StoragePath({} as any)).to.equal('/srv/nostr/files')
      } finally {
        if (previous === undefined) {
          delete process.env.NOSTR_CONFIG_DIR
        } else {
          process.env.NOSTR_CONFIG_DIR = previous
        }
      }
    })

    it('reads the largest file size, 10 MiB when it is not set', () => {
      expect(getNip96MaxFileSizeBytes({ nip96: { maxFileSizeBytes: 5 } } as any)).to.equal(5)
      expect(getNip96MaxFileSizeBytes({} as any)).to.equal(10 * 1024 * 1024)
    })
  })
})
