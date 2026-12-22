import * as chai from 'chai'
import * as sinon from 'sinon'
import knex from 'knex'
import sinonChai from 'sinon-chai'

import { Event, ParameterizedReplaceableEvent } from '../../../src/@types/event'
import { IEventRepository } from '../../../src/@types/repositories'
import { SubscriptionFilter } from '../../../src/@types/subscription'

chai.use(sinonChai)

const { expect } = chai

import { ContextMetadataKey, EventDeduplicationMetadataKey, EventKinds, EventTags } from '../../../src/constants/base'
import { DatabaseClient } from '../../../src/@types/base'
import { EventRepository } from '../../../src/repositories/event-repository'
import { MAX_IMPORTED_DELETION_TARGETS } from '../../../src/services/event-import-service'
import { createRecordingKnex } from './recording-knex'

describe('EventRepository', () => {
  let repository: IEventRepository
  let sandbox: sinon.SinonSandbox
  let dbClient: DatabaseClient
  let rrDbClient: DatabaseClient

  beforeEach(() => {
    sandbox = sinon.createSandbox()

    dbClient = knex({
      client: 'pg',
    })
    rrDbClient = knex({
      client: 'pg',
    })

    repository = new EventRepository(dbClient, rrDbClient)
  })

  afterEach(() => {
    dbClient.destroy()
    sandbox.restore()
  })

  describe('.findByFilters', () => {
    it('returns a function with stream and then', () => {
      expect(repository.findByFilters([{}])).to.have.property('stream')
      expect(repository.findByFilters([{}])).to.have.property('then')
      expect(repository.findByFilters([{}])).to.have.property('catch')
      expect(repository.findByFilters([{}])).to.have.property('finally')
    })

    it('throws error if filters is empty', () => {
      expect(() => repository.findByFilters([])).to.throw(Error, 'Filters cannot be empty')
    })

    it('omits LIMIT when defaultLimit is 0 (peer full feed)', () => {
      const query = repository.findByFilters([{}], { defaultLimit: 0 }).toString()

      expect(query).to.equal('select * from "events" order by "event_created_at" asc, "event_id" asc')
    })

    it('uses a positive defaultLimit for filters that omit one', () => {
      const query = repository.findByFilters([{}], { defaultLimit: 1000 }).toString()

      expect(query).to.equal('select * from "events" order by "event_created_at" asc, "event_id" asc limit 1000')
    })

    it('keeps an explicit filter limit over defaultLimit', () => {
      const query = repository.findByFilters([{ limit: 25 }], { defaultLimit: 1000 }).toString()

      expect(query).to.equal('select * from "events" order by "event_created_at" DESC, "event_id" asc limit 25')
    })

    it('excludes deleted and expired rows before applying the peer limit', () => {
      sandbox.stub(Date, 'now').returns(1_700_000_000_000)

      const query = repository
        .findByFilters([{}], { defaultLimit: 100, excludeDeleted: true })
        .toString()

      expect(query).to.include('"deleted_at" is null')
      expect(query).to.include('"expires_at" is null')
      expect(query).to.include('"expires_at" > 1700000000')
      expect(query).to.include('limit 100')
    })

    describe('1 filter', () => {
      it('selects all events', () => {
        const filters = [{}]

        const query = repository.findByFilters(filters).toString()

        expect(query).to.equal('select * from "events" order by "event_created_at" asc, "event_id" asc limit 500')
      })

      describe('authors', () => {
        it('selects no events given empty list of authors', () => {
          const filters: SubscriptionFilter[] = [{ authors: [] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where (1 = 0) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by one author', () => {
          const filters = [{ authors: ['22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793'] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where ("event_pubkey" in (X\'22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793\')) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by two authors', () => {
          const filters = [
            {
              authors: [
                '22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793',
                '32e1827635450ebb3c5a7d12c1f8e7b2b514439ac10a67eef3d9fd9c5c68e245',
              ],
            },
          ]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where ("event_pubkey" in (X\'22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793\', X\'32e1827635450ebb3c5a7d12c1f8e7b2b514439ac10a67eef3d9fd9c5c68e245\')) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by one author prefix (even length)', () => {
          const filters = [
            {
              authors: ['22e804'],
            },
          ]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where (substring("event_pubkey" from 1 for 3) = X\'22e804\') order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by one author prefix (odd length)', () => {
          const filters = [
            {
              authors: ['22e804f'],
            },
          ]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where (substring("event_pubkey" from 1 for 4) BETWEEN E\'\\\\x22e804f0\' AND E\'\\\\x22e804ff\') order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by two author prefix (first even, second odd)', () => {
          const filters = [
            {
              authors: ['22e804', '32e1827'],
            },
          ]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where (substring("event_pubkey" from 1 for 3) = X\'22e804\' or substring("event_pubkey" from 1 for 4) BETWEEN E\'\\\\x32e18270\' AND E\'\\\\x32e1827f\') order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })
      })

      describe('ids', () => {
        it('selects no events given empty list of ids', () => {
          const filters: SubscriptionFilter[] = [{ ids: [] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where (1 = 0) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by one id', () => {
          const filters = [{ ids: ['aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where ("event_id" in (X\'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\')) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by two ids', () => {
          const filters = [
            {
              ids: [
                'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
                'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',
              ],
            },
          ]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where ("event_id" in (X\'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\', X\'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\')) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by one id prefix (even length)', () => {
          const filters = [
            {
              ids: ['abcd'],
            },
          ]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where (substring("event_id" from 1 for 2) = X\'abcd\') order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by one id prefix (odd length)', () => {
          const filters = [
            {
              ids: ['abc'],
            },
          ]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where (substring("event_id" from 1 for 2) BETWEEN E\'\\\\xabc0\' AND E\'\\\\xabcf\') order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by two id prefix (first even, second odd)', () => {
          const filters = [
            {
              ids: ['abcdef', 'abc'],
            },
          ]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where (substring("event_id" from 1 for 3) = X\'abcdef\' or substring("event_id" from 1 for 2) BETWEEN E\'\\\\xabc0\' AND E\'\\\\xabcf\') order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })
      })

      describe('kinds', () => {
        it('selects no events given empty list of kinds', () => {
          const filters: SubscriptionFilter[] = [{ kinds: [] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where 1 = 0 order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by one kind', () => {
          const filters = [{ kinds: [1] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where "event_kind" in (1) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by two kinds', () => {
          const filters = [{ kinds: [1, 2] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where "event_kind" in (1, 2) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })
      })

      describe('since', () => {
        it('selects events since given timestamp', () => {
          const filters = [{ since: 1000 }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where "event_created_at" >= 1000 order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })
      })

      describe('until', () => {
        it('selects events until given timestamp', () => {
          const filters = [{ until: 1000 }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where "event_created_at" <= 1000 order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })
      })

      describe('limit', () => {
        it('selects 1000 events', () => {
          const filters = [{ limit: 1000 }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal('select * from "events" order by "event_created_at" DESC, "event_id" asc limit 1000')
        })
      })

      describe('#e', () => {
        it('selects no events given empty list of #e tags', () => {
          const filters = [{ '#e': [] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where (1 = 0) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by one #e tag', () => {
          const filters = [{ '#e': ['aaaaaa'] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where exists (select 1 from "event_tags" where "event_tags"."event_id" = "events"."event_id" and "event_tags"."tag_name" = \'e\' and ("event_tags"."tag_value" in (\'aaaaaa\'))) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by two #e tag', () => {
          const filters = [{ '#e': ['aaaaaa', 'bbbbbb'] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where exists (select 1 from "event_tags" where "event_tags"."event_id" = "events"."event_id" and "event_tags"."tag_name" = \'e\' and ("event_tags"."tag_value" in (\'aaaaaa\', \'bbbbbb\'))) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })
      })

      describe('#g', () => {
        it('selects geohash tags by prefix when criterion ends with wildcard', () => {
          const filters = [{ '#g': ['u4pruyd*'] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where exists (select 1 from "event_tags" where "event_tags"."event_id" = "events"."event_id" and "event_tags"."tag_name" = \'g\' and ("event_tags"."tag_value" like \'u4pruyd%\')) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('keeps geohash tags exact when criterion has no wildcard', () => {
          const filters = [{ '#g': ['u4pruyd'] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where exists (select 1 from "event_tags" where "event_tags"."event_id" = "events"."event_id" and "event_tags"."tag_name" = \'g\' and ("event_tags"."tag_value" in (\'u4pruyd\'))) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('matches exact geohashes and prefixes in the same tag condition', () => {
          const filters = [{ '#g': ['u4pruyd*', 'u4xx'] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where exists (select 1 from "event_tags" where "event_tags"."event_id" = "events"."event_id" and "event_tags"."tag_name" = \'g\' and ("event_tags"."tag_value" in (\'u4xx\') or "event_tags"."tag_value" like \'u4pruyd%\')) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })
      })

      describe('#p', () => {
        it('selects no events given empty list of #p tags', () => {
          const filters = [{ '#p': [] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where (1 = 0) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by one #p tag', () => {
          const filters = [{ '#p': ['aaaaaa'] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where exists (select 1 from "event_tags" where "event_tags"."event_id" = "events"."event_id" and "event_tags"."tag_name" = \'p\' and ("event_tags"."tag_value" in (\'aaaaaa\'))) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by two #p tag', () => {
          const filters = [{ '#p': ['aaaaaa', 'bbbbbb'] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where exists (select 1 from "event_tags" where "event_tags"."event_id" = "events"."event_id" and "event_tags"."tag_name" = \'p\' and ("event_tags"."tag_value" in (\'aaaaaa\', \'bbbbbb\'))) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })
      })

      describe('#r', () => {
        it('selects no events given empty list of #r tags', () => {
          const filters = [{ '#r': [] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where (1 = 0) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by one #r tag', () => {
          const filters = [{ '#r': ['aaaaaa'] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where exists (select 1 from "event_tags" where "event_tags"."event_id" = "events"."event_id" and "event_tags"."tag_name" = \'r\' and ("event_tags"."tag_value" in (\'aaaaaa\'))) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })

        it('selects events by two #r tag', () => {
          const filters = [{ '#r': ['aaaaaa', 'bbbbbb'] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where exists (select 1 from "event_tags" where "event_tags"."event_id" = "events"."event_id" and "event_tags"."tag_name" = \'r\' and ("event_tags"."tag_value" in (\'aaaaaa\', \'bbbbbb\'))) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })
      })

      describe('#d', () => {
        it('selects events by empty #d tag value', () => {
          const filters = [{ '#d': [''] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where exists (select 1 from "event_tags" where "event_tags"."event_id" = "events"."event_id" and "event_tags"."tag_name" = \'d\' and ("event_tags"."tag_value" in (\'\'))) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })
      })

      describe('ids and #e', () => {
        it('matches tags without joining event_tags, so event_id stays unambiguous', () => {
          const filters = [
            { ids: ['6b3cdd0302ded8068ad3f0269c74423ca4fee460f800f3d90103b63f14400407'], '#e': ['aaaaaa'] },
          ]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where ("event_id" in (X\'6b3cdd0302ded8068ad3f0269c74423ca4fee460f800f3d90103b63f14400407\')) and exists (select 1 from "event_tags" where "event_tags"."event_id" = "events"."event_id" and "event_tags"."tag_name" = \'e\' and ("event_tags"."tag_value" in (\'aaaaaa\'))) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })
      })

      describe('#e and #p', () => {
        it('requires a match for every tag name, one EXISTS per name', () => {
          const filters = [{ '#e': ['aaaaaa'], '#p': ['bbbbbb', 'cccccc'] }]

          const query = repository.findByFilters(filters).toString()

          expect(query).to.equal(
            'select * from "events" where exists (select 1 from "event_tags" where "event_tags"."event_id" = "events"."event_id" and "event_tags"."tag_name" = \'e\' and ("event_tags"."tag_value" in (\'aaaaaa\'))) and exists (select 1 from "event_tags" where "event_tags"."event_id" = "events"."event_id" and "event_tags"."tag_name" = \'p\' and ("event_tags"."tag_value" in (\'bbbbbb\', \'cccccc\'))) order by "event_created_at" asc, "event_id" asc limit 500',
          )
        })
      })
    })

    describe('2 filters', () => {
      it('selects union of both filters', () => {
        const filters = [{}, {}]

        const query = repository.findByFilters(filters).toString()

        expect(query).to.equal(
          '(select * from "events" order by "event_created_at" asc, "event_id" asc limit 500) union (select * from "events" order by "event_created_at" asc, "event_id" asc limit 500) order by "event_created_at" asc, "event_id" asc',
        )
      })

      it('keeps the first filter limit inside its own query', () => {
        const filters = [{ kinds: [7], limit: 1 }, { kinds: [1] }]

        const query = repository.findByFilters(filters).toString()

        expect(query).to.equal(
          '(select * from "events" where "event_kind" in (7) order by "event_created_at" DESC, "event_id" asc limit 1) union (select * from "events" where "event_kind" in (1) order by "event_created_at" asc, "event_id" asc limit 500) order by "event_created_at" DESC, "event_id" asc',
        )
      })
    })

    describe('many filters', () => {
      it('selects union of all filters', () => {
        const filters = [
          { kinds: [1] },
          { ids: ['aaaaa'] },
          { authors: ['bbbbb'] },
          { since: 1000 },
          { until: 1000 },
          { limit: 1000 },
        ]

        const query = repository.findByFilters(filters).toString()

        expect(query).to.equal(
          '(select * from "events" where "event_kind" in (1) order by "event_created_at" asc, "event_id" asc limit 500) union (select * from "events" where (substring("event_id" from 1 for 3) BETWEEN E\'\\\\xaaaaa0\' AND E\'\\\\xaaaaaf\') order by "event_created_at" asc, "event_id" asc limit 500) union (select * from "events" where (substring("event_pubkey" from 1 for 3) BETWEEN E\'\\\\xbbbbb0\' AND E\'\\\\xbbbbbf\') order by "event_created_at" asc, "event_id" asc limit 500) union (select * from "events" where "event_created_at" >= 1000 order by "event_created_at" asc, "event_id" asc limit 500) union (select * from "events" where "event_created_at" <= 1000 order by "event_created_at" asc, "event_id" asc limit 500) union (select * from "events" order by "event_created_at" DESC, "event_id" asc limit 1000) order by "event_created_at" asc, "event_id" asc',
        )
      })
    })

    describe('NIP-50: search', () => {
      let searchEnabledRepository: IEventRepository

      beforeEach(() => {
        searchEnabledRepository = new EventRepository(dbClient, rrDbClient, () => ({
          nip50: { enabled: true, language: 'simple', maxQueryLength: 256 },
        }) as any)
      })

      it('adds tsvector/tsquery WHERE clause when search is provided and enabled', () => {
        const filters = [{ search: 'bitcoin lightning' }]

        const query = searchEnabledRepository.findByFilters(filters).toString()

        expect(query).to.include("to_tsvector('simple'::regconfig, event_content) @@ plainto_tsquery('simple'::regconfig, 'bitcoin lightning')")
      })

      it('orders results by search_rank DESC when search is active', () => {
        const filters = [{ search: 'nostr relay' }]

        const query = searchEnabledRepository.findByFilters(filters).toString()

        expect(query).to.include('search_rank')
        expect(query).to.include('"search_rank" DESC')
      })

      it('applies default limit of 500 when search has no explicit limit', () => {
        const filters = [{ search: 'test query' }]

        const query = searchEnabledRepository.findByFilters(filters).toString()

        expect(query).to.include('limit 500')
      })

      it('applies custom limit when search has explicit limit', () => {
        const filters = [{ search: 'test query', limit: 20 }]

        const query = searchEnabledRepository.findByFilters(filters).toString()

        expect(query).to.include('limit 20')
      })

      it('combines search with kinds filter', () => {
        const filters = [{ search: 'bitcoin', kinds: [1] }]

        const query = searchEnabledRepository.findByFilters(filters).toString()

        expect(query).to.include("plainto_tsquery('simple'::regconfig, 'bitcoin')")
        expect(query).to.include('"event_kind" in (1)')
      })

      it('matches generic tags with EXISTS when search is combined with a tag filter', () => {
        const filters = [{ search: 'bitcoin', '#p': ['a', 'b'] }]

        const query = searchEnabledRepository.findByFilters(filters).toString()

        expect(query).to.include('select events.*, ts_rank(')
        expect(query).to.not.include('distinct')
        expect(query).to.not.include('join')
        expect(query).to.include("plainto_tsquery('simple'::regconfig, 'bitcoin')")
        expect(query).to.include('exists (select 1 from "event_tags"')
        expect(query).to.include('"event_tags"."tag_name" = \'p\'')
      })

      it('ignores search filter when NIP-50 is disabled', () => {
        const disabledRepository = new EventRepository(dbClient, rrDbClient, () => ({
          nip50: { enabled: false },
        }) as any)
        const filters = [{ search: 'bitcoin' }]

        const query = disabledRepository.findByFilters(filters).toString()

        expect(query).to.not.include('tsvector')
        expect(query).to.not.include('tsquery')
        expect(query).to.not.include('search_rank')
      })

      it('ignores search filter when no settings are provided', () => {
        const noSettingsRepository = new EventRepository(dbClient, rrDbClient)
        const filters = [{ search: 'bitcoin' }]

        const query = noSettingsRepository.findByFilters(filters).toString()

        expect(query).to.not.include('tsvector')
        expect(query).to.not.include('tsquery')
      })

      it('uses configured language for text search', () => {
        const englishRepository = new EventRepository(dbClient, rrDbClient, () => ({
          nip50: { enabled: true, language: 'english' },
        }) as any)
        const filters = [{ search: 'running' }]

        const query = englishRepository.findByFilters(filters).toString()

        expect(query).to.include("to_tsvector('english'::regconfig, event_content)")
        expect(query).to.include("plainto_tsquery('english'::regconfig, 'running')")
      })

      it('truncates search query to maxQueryLength', () => {
        const shortMaxRepository = new EventRepository(dbClient, rrDbClient, () => ({
          nip50: { enabled: true, language: 'simple', maxQueryLength: 5 },
        }) as any)
        const filters = [{ search: 'bitcoinlightning' }]

        const query = shortMaxRepository.findByFilters(filters).toString()

        expect(query).to.include("plainto_tsquery('simple'::regconfig, 'bitco')")
      })
    })

    describe('NIP-56: hideActionableReports', () => {
      let hideEnabledRepository: IEventRepository

      beforeEach(() => {
        hideEnabledRepository = new EventRepository(dbClient, rrDbClient, () => ({
          nip56: { enabled: true, trustedModerators: [], hideActionableReports: true },
        }) as any)
      })

      it('adds a NOT EXISTS clause against reports when enabled', () => {
        const filters = [{ kinds: [1] }]

        const query = hideEnabledRepository.findByFilters(filters).toString()

        expect(query).to.include('not exists')
        expect(query).to.include('from "reports"')
        expect(query).to.include('"reports"."actionable" = true')
        expect(query).to.include('reports.reported_event_id = events.event_id')
        expect(query).to.include('reports.reported_pubkey = events.event_pubkey')
      })

      it('applies the exclusion to countByFilters too', async () => {
        const fromStub = sandbox.stub(rrDbClient, 'from').returns({
          count: () => ({
            first: async () => ({ count: '0' }),
          }),
        } as any)

        await hideEnabledRepository.countByFilters([{ kinds: [1] }])

        const sql = fromStub.firstCall.args[0].toString()
        expect(sql).to.include('not exists')
        expect(sql).to.include('from "reports"')
      })

      it('omits the clause when hideActionableReports is false', () => {
        const disabledRepository = new EventRepository(dbClient, rrDbClient, () => ({
          nip56: { enabled: true, trustedModerators: [], hideActionableReports: false },
        }) as any)
        const filters = [{ kinds: [1] }]

        const query = disabledRepository.findByFilters(filters).toString()

        expect(query).to.not.include('reports')
      })

      it('omits the clause when nip56 is disabled even if hideActionableReports is true', () => {
        const disabledRepository = new EventRepository(dbClient, rrDbClient, () => ({
          nip56: { enabled: false, trustedModerators: [], hideActionableReports: true },
        }) as any)
        const filters = [{ kinds: [1] }]

        const query = disabledRepository.findByFilters(filters).toString()

        expect(query).to.not.include('reports')
      })

      it('omits the clause when no settings are provided', () => {
        const noSettingsRepository = new EventRepository(dbClient, rrDbClient)
        const filters = [{ kinds: [1] }]

        const query = noSettingsRepository.findByFilters(filters).toString()

        expect(query).to.not.include('reports')
      })

      it('composes with other filter conditions', () => {
        const filters = [{ authors: ['a'.repeat(64)], kinds: [1] }]

        const query = hideEnabledRepository.findByFilters(filters).toString()

        expect(query).to.include('"event_kind" in (1)')
        expect(query).to.include('not exists')
      })
    })
  })

  describe('.findStoredReplaceable', () => {
    const pubkey = 'a'.repeat(64)

    it('returns a function with stream and then', () => {
      const result = repository.findStoredReplaceable(pubkey, 0)

      expect(result).to.have.property('stream')
      expect(result).to.have.property('then')
    })

    it('selects the newest event of the author and kind, the lower id first on a tie', () => {
      const query = repository.findStoredReplaceable(pubkey, 0).toString()

      expect(query).to.equal(
        'select "events"."event_created_at", "events"."event_id" from "events" ' +
          `where "events"."event_pubkey" = X'${pubkey}' and "events"."event_kind" = 0 ` +
          'order by "events"."event_created_at" desc, "events"."event_id" asc limit 1',
      )
    })

    it('does not hide reported, deleted or expired events, because they still hold the slot', () => {
      const query = repository.findStoredReplaceable(pubkey, 0).toString()

      expect(query).not.to.contain('reports')
      expect(query).not.to.contain('deleted_at')
      expect(query).not.to.contain('expires_at')
    })

    it('does not add the NIP-56 exclusion even when hideActionableReports is on', () => {
      const settings = () => ({ nip56: { enabled: true, hideActionableReports: true } }) as any
      const hiding = new EventRepository(dbClient, rrDbClient, settings)

      expect(hiding.findStoredReplaceable(pubkey, 0).toString()).not.to.contain('reports')
      expect(hiding.findByFilters([{ authors: [pubkey], kinds: [0] }]).toString()).to.contain('reports')
    })

    it('reads the primary, not the replica', () => {
      const primaryTables: string[] = []
      const replicaTables: string[] = []
      const primary: any = (table: string) => {
        primaryTables.push(table)
        return (dbClient as any)(table)
      }
      const replica: any = (table: string) => {
        replicaTables.push(table)
        return (rrDbClient as any)(table)
      }

      new EventRepository(primary, replica).findStoredReplaceable(pubkey, 0)

      expect(primaryTables).to.deep.equal(['events'])
      expect(replicaTables).to.deep.equal([])
    })
  })

  describe('.findReconciliationItems', () => {
    const NOW_SECONDS = 1791658580
    const LIVE_EVENTS_CLAUSE =
      '"events"."deleted_at" is null and ("events"."expires_at" is null or "events"."expires_at" > 1791658580)'
    const ORDER_CLAUSE = 'order by "events"."event_created_at" asc, "events"."event_id" asc'

    beforeEach(() => {
      sandbox.stub(Date, 'now').returns(NOW_SECONDS * 1000)
    })

    it('returns a function with stream and then', () => {
      const result = repository.findReconciliationItems({})

      expect(result).to.have.property('stream')
      expect(result).to.have.property('then')
    })

    it('selects only created_at and id, oldest first, skipping deleted and expired events', () => {
      const query = repository.findReconciliationItems({}).toString()

      expect(query).to.equal(
        `select "events"."event_created_at", "events"."event_id" from "events" where ${LIVE_EVENTS_CLAUSE} ${ORDER_CLAUSE}`,
      )
    })

    it('applies the filter conditions', () => {
      const query = repository
        .findReconciliationItems({ kinds: [1], authors: ['a'.repeat(64)], since: 5, until: 9 })
        .toString()

      expect(query).to.include(`"event_pubkey" in (X'${'a'.repeat(64)}')`)
      expect(query).to.include('"event_kind" in (1)')
      expect(query).to.include('"event_created_at" >= 5')
      expect(query).to.include('"event_created_at" <= 9')
      expect(query).to.include(LIVE_EVENTS_CLAUSE)
    })

    it('ignores the filter limit, since reconciliation needs the whole matching set', () => {
      const query = repository.findReconciliationItems({ kinds: [1], limit: 3 }).toString()

      expect(query).to.not.include('limit')
      expect(query).to.include(ORDER_CLAUSE)
    })

    it('applies a row cap when the caller asks for one, after the ordering', () => {
      const query = repository.findReconciliationItems({ kinds: [1] }, 101).toString()

      expect(query).to.match(/order by "events"\."event_created_at" asc, "events"\."event_id" asc limit 101$/)
    })

    it('applies tag filters', () => {
      const query = repository.findReconciliationItems({ '#e': ['b'.repeat(64)] } as any).toString()

      expect(query).to.include('event_tags')
      expect(query).to.include(LIVE_EVENTS_CLAUSE)
    })

    it('excludes events matching an actionable report when hiding is enabled', () => {
      const hideEnabledRepository = new EventRepository(
        dbClient,
        rrDbClient,
        () =>
          ({
            nip56: { enabled: true, trustedModerators: [], hideActionableReports: true },
          }) as any,
      )

      const query = hideEnabledRepository.findReconciliationItems({ kinds: [1] }).toString()

      expect(query).to.include('not exists')
      expect(query).to.include('"reports"."actionable" = true')
    })

    it('does not touch the reports table when hiding is disabled', () => {
      const query = repository.findReconciliationItems({ kinds: [1] }).toString()

      expect(query).to.not.include('reports')
    })
  })

  describe('.countByFilters', () => {
    it('throws error if filters is empty', async () => {
      try {
        await repository.countByFilters([])
        expect.fail('Expected countByFilters to throw')
      } catch (error) {
        expect((error as Error).message).to.equal('Filters cannot be empty')
      }
    })

    it('returns count value from query result', async () => {
      sandbox.stub(rrDbClient, 'from').returns({
        count: () => ({
          first: async () => ({ count: '42' }),
        }),
      } as any)

      const result = await repository.countByFilters([{}])

      expect(result).to.equal(42)
    })

    it('counts rows with count(*) since no filter yields an event twice', async () => {
      const countStub = sandbox.stub().returns({
        first: async () => ({ count: '1' }),
      })

      sandbox.stub(rrDbClient, 'from').returns({ count: countStub } as any)

      await repository.countByFilters([{ '#e': ['aaaaaa'] } as any])

      expect(countStub).to.have.been.calledOnceWithExactly({ count: '*' })
    })

    it('builds union query when there are multiple filters', async () => {
      const fromStub = sandbox.stub(rrDbClient, 'from').returns({
        count: () => ({
          first: async () => ({ count: '1' }),
        }),
      } as any)

      await repository.countByFilters([{ kinds: [1] }, { authors: ['22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793'] }])

      const sql = fromStub.firstCall.args[0].toString()
      expect(sql).to.include(' union ')
    })

    it('matches generic tag filters with EXISTS on event_tags', async () => {
      const fromStub = sandbox.stub(rrDbClient, 'from').returns({
        count: () => ({
          first: async () => ({ count: '1' }),
        }),
      } as any)

      await repository.countByFilters([{ '#e': ['aaaaaa'] } as any])

      const sql = fromStub.firstCall.args[0].toString()
      expect(sql).to.include('exists (select 1 from "event_tags"')
      expect(sql).to.include('"event_tags"."tag_name" = \'e\'')
      expect(sql).to.include('"event_tags"."tag_value" in (\'aaaaaa\')')
      expect(sql).to.not.include('join')
    })

    it('requires a match for every tag name in a filter', async () => {
      const fromStub = sandbox.stub(rrDbClient, 'from').returns({
        count: () => ({
          first: async () => ({ count: '1' }),
        }),
      } as any)

      await repository.countByFilters([{ '#e': ['aaaaaa'], '#p': ['bbbbbb'] } as any])

      const sql = fromStub.firstCall.args[0].toString()
      expect(sql.match(/exists \(select 1 from "event_tags"/g)).to.have.lengthOf(2)
      expect(sql).to.include('"event_tags"."tag_name" = \'e\' and ("event_tags"."tag_value" in (\'aaaaaa\')))')
      expect(sql).to.include(
        ') and exists (select 1 from "event_tags" where "event_tags"."event_id" = "events"."event_id" and "event_tags"."tag_name" = \'p\'',
      )
    })

    it('keeps each filter limit inside its own branch of the union', async () => {
      const fromStub = sandbox.stub(rrDbClient, 'from').returns({
        count: () => ({
          first: async () => ({ count: '1' }),
        }),
      } as any)

      await repository.countByFilters([{ kinds: [7], limit: 1 }, { kinds: [1] }])

      const sql = fromStub.firstCall.args[0].toString()
      expect(sql).to.match(/^\(select "events"\."event_id" from "events" where "event_kind" in \(7\) /)
      expect(sql).to.include('order by "event_created_at" DESC, "event_id" asc limit 1) union (select')
      // Nothing may follow the last branch, or it would apply to the whole union.
      expect(sql).to.match(/\)$/)
    })

    it('applies limit ordering when a filter includes limit', async () => {
      const fromStub = sandbox.stub(rrDbClient, 'from').returns({
        count: () => ({
          first: async () => ({ count: '1' }),
        }),
      } as any)

      await repository.countByFilters([{ limit: 3 }])

      const sql = fromStub.firstCall.args[0].toString()
      expect(sql).to.include('order by "event_created_at" DESC, "event_id" asc limit 3')
    })

    it('filters out deleted and expired events', async () => {
      const fromStub = sandbox.stub(rrDbClient, 'from').returns({
        count: () => ({
          first: async () => ({ count: '1' }),
        }),
      } as any)

      await repository.countByFilters([{ kinds: [1] }])

      const sql = fromStub.firstCall.args[0].toString()
      expect(sql).to.include('"events"."deleted_at" is null')
      expect(sql).to.include('"events"."expires_at" is null')
      expect(sql).to.include('"events"."expires_at" >')
    })

    it('projects event_id exactly once for generic tag filters', async () => {
      const fromStub = sandbox.stub(rrDbClient, 'from').returns({
        count: () => ({
          first: async () => ({ count: '1' }),
        }),
      } as any)

      await repository.countByFilters([{ '#e': ['aaaaaa'] } as any])

      const sql = fromStub.firstCall.args[0].toString()
      expect(sql).to.include('select "events"."event_id" from "events" where exists (select 1 from "event_tags"')
      expect(sql).to.not.include('"events"."event_id", "events"."event_id"')
    })

    it('projects the same columns in both branches of a mixed union', async () => {
      const fromStub = sandbox.stub(rrDbClient, 'from').returns({
        count: () => ({
          first: async () => ({ count: '1' }),
        }),
      } as any)

      await repository.countByFilters([{ kinds: [1] }, { '#e': ['aaaaaa'] } as any])

      const sql = fromStub.firstCall.args[0].toString()
      expect(sql.match(/select "events"\."event_id" from "events"/g)).to.have.lengthOf(2)
    })
  })

  describe('.create', () => {
    let insertStub: sinon.SinonStub
    beforeEach(() => {
      insertStub = sandbox.stub(repository, 'insert' as any)
    })

    it('calls insert with given event and returns row count', async () => {
      const event: Event = {
        id: '6b3cdd0302ded8068ad3f0269c74423ca4fee460f800f3d90103b63f14400407',
        pubkey: '22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793',
        created_at: 1648351380,
        kind: 1,
        tags: [
          [
            EventTags.Pubkey,
            '8355095016fddbe31fcf1453b26f613553e9758cf2263e190eac8fd96a3d3de9',
            'wss://nostr-pub.wellorder.net',
          ],
          [
            EventTags.Event,
            '7377fa81fc6c7ae7f7f4ef8938d4a603f7bf98183b35ab128235cc92d4bebf96',
            'wss://nostr-relay.untethr.me',
          ],
        ],
        content: "I've set up mirroring between relays: https://i.imgur.com/HxCDipB.png",
        sig: 'b37adfed0e6398546d623536f9ddc92b95b7dc71927e1123266332659253ecd0ffa91ddf2c0a82a8426c5b363139d28534d6cac893b8a810149557a3f6d36768',
      }

      insertStub.returns({ then: sinon.stub().yields({ rowCount: 1 }) })

      const result = await repository.create(event)

      expect(insertStub).to.have.been.calledOnceWithExactly(event)
      expect(result).to.equal(1)
    })
  })

  describe('.insert', () => {
    it('inserts event if there is no conflict', () => {
      const event: Event = {
        id: '6b3cdd0302ded8068ad3f0269c74423ca4fee460f800f3d90103b63f14400407',
        pubkey: '22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793',
        created_at: 1648351380,
        kind: 1,
        tags: [
          [
            EventTags.Pubkey,
            '8355095016fddbe31fcf1453b26f613553e9758cf2263e190eac8fd96a3d3de9',
            'wss://nostr-pub.wellorder.net',
          ],
          [
            EventTags.Event,
            '7377fa81fc6c7ae7f7f4ef8938d4a603f7bf98183b35ab128235cc92d4bebf96',
            'wss://nostr-relay.untethr.me',
          ],
        ],
        content: "I've set up mirroring between relays: https://i.imgur.com/HxCDipB.png",
        sig: 'b37adfed0e6398546d623536f9ddc92b95b7dc71927e1123266332659253ecd0ffa91ddf2c0a82a8426c5b363139d28534d6cac893b8a810149557a3f6d36768',
        [ContextMetadataKey]: { remoteAddress: { address: '::1' } as any },
      }

      const query = (repository as any).insert(event).toString()

      expect(query).to.equal(
        'insert into "events" ("event_content", "event_created_at", "event_id", "event_kind", "event_pubkey", "event_signature", "event_tags", "expires_at", "remote_address") values (\'I\'\'ve set up mirroring between relays: https://i.imgur.com/HxCDipB.png\', 1648351380, X\'6b3cdd0302ded8068ad3f0269c74423ca4fee460f800f3d90103b63f14400407\', 1, X\'22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793\', X\'b37adfed0e6398546d623536f9ddc92b95b7dc71927e1123266332659253ecd0ffa91ddf2c0a82a8426c5b363139d28534d6cac893b8a810149557a3f6d36768\', \'[["p","8355095016fddbe31fcf1453b26f613553e9758cf2263e190eac8fd96a3d3de9","wss://nostr-pub.wellorder.net"],["e","7377fa81fc6c7ae7f7f4ef8938d4a603f7bf98183b35ab128235cc92d4bebf96","wss://nostr-relay.untethr.me"]]\', NULL, \'::1\') on conflict do nothing',
      )
    })

    it('preserves subject tag when serializing text note tags', () => {
      const event: Event = {
        id: '6b3cdd0302ded8068ad3f0269c74423ca4fee460f800f3d90103b63f14400407',
        pubkey: '22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793',
        created_at: 1648351380,
        kind: 1,
        tags: [[EventTags.Subject, 'Weekly notes']],
        content: 'hello',
        sig: 'b37adfed0e6398546d623536f9ddc92b95b7dc71927e1123266332659253ecd0ffa91ddf2c0a82a8426c5b363139d28534d6cac893b8a810149557a3f6d36768',
        [ContextMetadataKey]: { remoteAddress: { address: '::1' } as any },
      }

      const query = (repository as any).insert(event).toString()

      expect(query).to.include('[["subject","Weekly notes"]]')
    })
  })

  describe('deleteByPubkeyAndIds', () => {
    it('marks event as deleted by pubkey & event_id if not deleted', () => {
      const query = repository.deleteByPubkeyAndIds('001122', ['aabbcc', 'ddeeff']).toString()

      expect(query).to.equal(
        'update "events" set "deleted_at" = now() where "event_pubkey" = X\'001122\' and "event_id" in (X\'aabbcc\', X\'ddeeff\') and not "event_kind" = 62 and "event_kind" <> 5 and "deleted_at" is null',
      )
    })

    it('binds exactly the 65,535 parameters PostgreSQL allows at the import limit for deletion targets', () => {
      const ids = Array.from({ length: MAX_IMPORTED_DELETION_TARGETS }, (_, index) =>
        index.toString(16).padStart(64, '0'),
      )

      const { bindings } = (repository.deleteByPubkeyAndIds('00'.repeat(32), ids) as any).toSQL()

      // If this statement changes, MAX_IMPORTED_DELETION_TARGETS has to change with it.
      expect(bindings).to.have.length(65_535)
    })
  })

  describe('hasActiveRequestToVanish', () => {
    const pubkey = '22'.repeat(32)

    it('reads the primary, not the replica', async () => {
      const primary = createRecordingKnex()
      const replica = createRecordingKnex()
      primary.respondWith([{ event_id: Buffer.alloc(32) }])

      const result = await new EventRepository(primary.db, replica.db).hasActiveRequestToVanish(pubkey)

      expect(result).to.equal(true)
      expect(primary.queries).to.have.length(1)
      expect(replica.queries).to.be.empty
    })

    it('runs one bounded query on the client it is given', async () => {
      const primary = createRecordingKnex()
      const replica = createRecordingKnex()
      const transaction = createRecordingKnex()

      const result = await new EventRepository(primary.db, replica.db).hasActiveRequestToVanish(pubkey, transaction.db)

      expect(result).to.equal(false)
      expect(transaction.queries).to.deep.equal([
        {
          sql: 'select "event_id" from "events" where "event_pubkey" = $1 and "event_kind" = $2 and "deleted_at" is null limit $3',
          bindings: [Buffer.from(pubkey, 'hex'), EventKinds.REQUEST_TO_VANISH, 1],
        },
      ])
      expect(primary.queries).to.be.empty
      expect(replica.queries).to.be.empty
    })
  })

  describe('deleteExpiredAndRetained', () => {
    it('returns zero counts when retention is disabled', async () => {
      const result = await repository.deleteExpiredAndRetained({ maxDays: 0 })

      expect(result).to.deep.equal({
        deleted: 0,
        expired: 0,
        retained: 0,
      })
    })

    it('builds a purge query with deduplicated kind and pubkey whitelists', () => {
      sandbox.useFakeTimers(new Date('2023-11-14T22:13:20.000Z'))

      const query = repository
        .deleteExpiredAndRetained({
          maxDays: 7,
          kindWhitelist: [1, [10000, 19999], 1],
          pubkeyWhitelist: ['001122'],
        })
        .toString()

      expect(query).to.equal(
        'delete from "events" where "event_id" in (select "event_id" from "events" where ("expires_at" < 1700000000 or "deleted_at" is not null or "event_created_at" < 1699395200) and not ("event_kind" = 1 or "event_kind" between 10000 and 19999 or "event_kind" = 62) and "event_pubkey" not in (X\'001122\') limit 1000) returning "deleted_at", "expires_at", "event_created_at"',
      )
    })

    describe('with plan retention', () => {
      beforeEach(() => {
        sandbox.useFakeTimers(new Date('2023-11-14T22:13:20.000Z'))
      })

      // knex prints dates in the local time zone of the machine, so the moment is masked.
      const purge = (options: Parameters<typeof repository.deleteExpiredAndRetained>[0]) =>
        repository
          .deleteExpiredAndRetained(options)
          .toString()
          .replace(/'\d{4}-\d{2}-\d{2}[ T][^']*'/g, '<now>')
  describe('event bans', () => {
    const id = '33'.repeat(32)

    it('bans an id and deletes the stored copy in one transaction', async () => {
      const primary = createRecordingKnex()
      const replica = createRecordingKnex()
      primary.respondWith([], [], 1, 1)

      await new EventRepository(primary.db, replica.db).banEvent(id, 'spam')

      // The lock that makes the ban wait for the inserts in flight comes first, inside the transaction.
      expect(primary.steps).to.deep.equal(['begin', 'set', 'lock', 'insert', 'update', 'commit'])
      expect(primary.queries[0].sql).to.equal("set local lock_timeout = '5s'")
      expect(primary.queries[1].sql).to.equal('lock table events in share row exclusive mode')
      primary.queries.splice(0, 2)
      expect(primary.queries[0].sql).to.equal(
        'insert into "banned_events" ("event_id", "reason") values ($1, $2) on conflict ("event_id") do update set "reason" = excluded."reason"',
      )
      expect(primary.queries[0].bindings).to.deep.equal([Buffer.from(id, 'hex'), 'spam'])
      expect(primary.queries[1].sql).to.equal(
        'update "events" set "deleted_at" = now() where "event_id" = $1 and "deleted_at" is null',
      )
      expect(primary.queries[1].bindings).to.deep.equal([Buffer.from(id, 'hex')])
      expect(replica.queries).to.be.empty
    })

    it('stores no reason as null', async () => {
      const primary = createRecordingKnex()
      primary.respondWith([], [], 1, 0)

      await new EventRepository(primary.db, createRecordingKnex().db).banEvent(id)

      expect(primary.queries[2].bindings).to.deep.equal([Buffer.from(id, 'hex'), null])
    })

    it('says whether unbanning removed a ban', async () => {
      const primary = createRecordingKnex()
      primary.respondWith(1, 0)
      const repo = new EventRepository(primary.db, createRecordingKnex().db)

      expect(await repo.unbanEvent(id)).to.equal(true)
      expect(await repo.unbanEvent(id)).to.equal(false)
      expect(primary.queries[0].sql).to.equal('delete from "banned_events" where "event_id" = $1')
    })

    it('reads whether an id is banned from the primary, not the replica', async () => {
      const primary = createRecordingKnex()
      const replica = createRecordingKnex()
      primary.respondWith([{ event_id: Buffer.from(id, 'hex') }], [])
      const repo = new EventRepository(primary.db, replica.db)

      expect(await repo.isEventBanned(id)).to.equal(true)
      expect(await repo.isEventBanned(id)).to.equal(false)
      expect(replica.queries).to.be.empty
    })

    it('reads whether an event is stored from the primary, without any visibility filter', async () => {
      const primary = createRecordingKnex()
      const replica = createRecordingKnex()
      primary.respondWith([{ event_id: Buffer.from(id, 'hex') }], [])
      const repo = new EventRepository(primary.db, replica.db)

      expect(await repo.isEventStored(id)).to.equal(true)
      expect(await repo.isEventStored(id)).to.equal(false)
      expect(primary.queries[0].sql).to.equal('select "event_id" from "events" where "event_id" = $1 limit $2')
      expect(replica.queries).to.be.empty
    })

    it('lists the banned ids as hex with their reasons, newest first', async () => {
      const primary = createRecordingKnex()
      primary.respondWith([
        { event_id: Buffer.from(id, 'hex'), reason: 'spam' },
        { event_id: Buffer.from('44'.repeat(32), 'hex'), reason: null },
      ])

      const banned = await new EventRepository(primary.db, createRecordingKnex().db).findBannedEvents()

      expect(banned).to.deep.equal([
        { id, reason: 'spam' },
        { id: '44'.repeat(32), reason: null },
      ])
      expect(primary.queries[0].sql).to.equal(
        'select "event_id", "reason" from "banned_events" order by "banned_at" desc',
      )
    })
  })


      it('purges as before when no plan has its own retention', () => {
        expect(purge({ maxDays: 7, planRetention: [] })).to.equal(purge({ maxDays: 7 }))
      })

      it('holds the subscribers of a plan to its retention and everyone else to the global one', () => {
        const query = purge({ maxDays: 7, planRetention: [{ planId: 'premium', maxDays: 90 }] })

        // 1700000000 is now; 7 days back is 1699395200, 90 days back is 1692224000
        const active =
          'not "status" = \'expired\' and (COALESCE(grace_ends_at, current_period_end) IS NULL or COALESCE(grace_ends_at, current_period_end) > <now>)'
        expect(query).to.equal(
          'delete from "events" where "event_id" in (select "event_id" from "events" where ("expires_at" < 1700000000 or "deleted_at" is not null' +
            ` or ("event_created_at" < 1699395200 and "event_pubkey" not in (select "pubkey" from "user_subscriptions" where "plan_id" in ('premium') and ${active}))` +
            ` or ("event_created_at" < 1692224000 and "event_pubkey" in (select "pubkey" from "user_subscriptions" where "plan_id" in ('premium') and ${active})))` +
            ' and not ("event_kind" = 62) limit 1000) returning "deleted_at", "expires_at", "event_created_at"',
        )
      })

      it('keeps the whitelists in force for subscribers too', () => {
        const query = purge({
          maxDays: 7,
          kindWhitelist: [1],
          pubkeyWhitelist: ['001122'],
          planRetention: [{ planId: 'premium', maxDays: 90 }],
        })

        expect(query).to.contain('and not ("event_kind" = 1 or "event_kind" = 62) and "event_pubkey" not in (X\'001122\') limit 1000')
      })

      it('gives each plan its own window, excluding the subscribers of all of them from the global one', () => {
        const query = purge({
          maxDays: 7,
          planRetention: [
            { planId: 'basic', maxDays: 30 },
            { planId: 'vip', maxDays: 365 },
          ],
        })

        expect(query).to.contain(`"event_created_at" < 1699395200 and "event_pubkey" not in (select "pubkey" from "user_subscriptions" where "plan_id" in ('basic', 'vip')`)
        expect(query).to.contain(`"event_created_at" < ${1700000000 - 30 * 86400} and "event_pubkey" in (select "pubkey" from "user_subscriptions" where "plan_id" in ('basic')`)
        expect(query).to.contain(`"event_created_at" < ${1700000000 - 365 * 86400} and "event_pubkey" in (select "pubkey" from "user_subscriptions" where "plan_id" in ('vip')`)
      })

      it('applies a plan retention that is shorter than the global one', () => {
        expect(purge({ maxDays: 90, planRetention: [{ planId: 'free', maxDays: 7 }] })).to.contain(
          `"event_created_at" < 1699395200 and "event_pubkey" in (select "pubkey" from "user_subscriptions" where "plan_id" in ('free')`,
        )
      })

      it('only counts subscriptions whose access has not ended, so an expired subscriber falls back to the global window', () => {
        const query = purge({ maxDays: 7, planRetention: [{ planId: 'premium', maxDays: 90 }] })

        expect(query).to.contain('not "status" = \'expired\'')
        expect(query).to.contain('COALESCE(grace_ends_at, current_period_end) IS NULL')
        expect(query).to.contain('COALESCE(grace_ends_at, current_period_end) > <now>')
      })

      it('ignores plan retentions that are not positive numbers', () => {
        const options = { maxDays: 7 }

        expect(
          purge({
            ...options,
            planRetention: [
              { planId: 'zero', maxDays: 0 },
              { planId: 'negative', maxDays: -5 },
              { planId: 'nan', maxDays: Number.NaN },
            ],
          }),
        ).to.equal(purge(options))
      })

      it('does not purge anything when the global retention is off, whatever the plans say', async () => {
        const result = await repository.deleteExpiredAndRetained({
          maxDays: 0,
          planRetention: [{ planId: 'premium', maxDays: 90 }],
        })

        expect(result).to.deep.equal({ deleted: 0, expired: 0, retained: 0 })
      })

      it('counts a row purged by a longer or shorter plan window as retained', () => {
        const now = 1700000000
        const result = (repository as any).mapToPurgeCounts(
          [
            // purged by a 7 day plan window although it is newer than the 90 day global one
            { deleted_at: null, expires_at: null, event_created_at: now - 20 * 86400 },
            { deleted_at: null, expires_at: null, event_created_at: now - 120 * 86400 },
          ],
          now,
          now - 7 * 86400,
        )

        expect(result.retained).to.equal(2)
      })
    })

    it('maps purged rows to deleted, expired, and retained counts', () => {
      const result = (repository as any).mapToPurgeCounts(
        [
          { deleted_at: new Date(), expires_at: null, event_created_at: 90 },
          { deleted_at: null, expires_at: 95, event_created_at: 90 },
          { deleted_at: null, expires_at: null, event_created_at: 40 },
          { deleted_at: null, expires_at: null, event_created_at: 80 },
        ],
        100,
        50,
      )

      expect(result).to.deep.equal({
        deleted: 1,
        expired: 1,
        retained: 1,
      })
    })
  })

  describe('upsert', () => {
    it('replaces event based on event_pubkey and event_kind', () => {
      const event: Event = {
        id: 'e527fe8b0f64a38c6877f943a9e8841074056ba72aceb31a4c85e6d10b27095a',
        pubkey: '55b702c167c85eb1c2d5ab35d68bedd1a35b94c01147364d2395c2f66f35a503',
        created_at: 1564498626,
        kind: 0,
        tags: [],
        content:
          '{"name":"ottman@minds.io","about":"","picture":"https://feat-2311-nostr.minds.io/icon/1002952989368913934/medium/1564498626/1564498626/1653379539"}',
        sig: 'd1de98733de2b412549aa64454722d9b66ab3c68e9e0d0f9c5d42e7bd54c30a06174364b683d2c8dbb386ff47f31e6cb7e2f3c3498d8819ee80421216c8309a9',
        [ContextMetadataKey]: { remoteAddress: { address: '::1' } as any },
      }

      const query = repository.upsert(event).toString()

      expect(query).to.equal(
        'insert into "events" ("deleted_at", "event_content", "event_created_at", "event_deduplication", "event_id", "event_kind", "event_pubkey", "event_signature", "event_tags", "expires_at", "remote_address") values (NULL, \'{"name":"ottman@minds.io","about":"","picture":"https://feat-2311-nostr.minds.io/icon/1002952989368913934/medium/1564498626/1564498626/1653379539"}\', 1564498626, \'["55b702c167c85eb1c2d5ab35d68bedd1a35b94c01147364d2395c2f66f35a503",0]\', X\'e527fe8b0f64a38c6877f943a9e8841074056ba72aceb31a4c85e6d10b27095a\', 0, X\'55b702c167c85eb1c2d5ab35d68bedd1a35b94c01147364d2395c2f66f35a503\', X\'d1de98733de2b412549aa64454722d9b66ab3c68e9e0d0f9c5d42e7bd54c30a06174364b683d2c8dbb386ff47f31e6cb7e2f3c3498d8819ee80421216c8309a9\', \'[]\', NULL, \'::1\') on conflict (event_pubkey, event_kind, event_deduplication) WHERE (event_kind = 0 OR event_kind = 3 OR event_kind = 41 OR (event_kind >= 10000 AND event_kind < 20000)) OR (event_kind >= 30000 AND event_kind < 40000) do update set "event_id" = X\'e527fe8b0f64a38c6877f943a9e8841074056ba72aceb31a4c85e6d10b27095a\',"event_created_at" = 1564498626,"event_tags" = \'[]\',"event_content" = \'{"name":"ottman@minds.io","about":"","picture":"https://feat-2311-nostr.minds.io/icon/1002952989368913934/medium/1564498626/1564498626/1653379539"}\',"event_signature" = X\'d1de98733de2b412549aa64454722d9b66ab3c68e9e0d0f9c5d42e7bd54c30a06174364b683d2c8dbb386ff47f31e6cb7e2f3c3498d8819ee80421216c8309a9\',"remote_address" = \'::1\',"expires_at" = NULL,"deleted_at" = NULL where ("events"."event_created_at" < 1564498626 or ("events"."event_created_at" = 1564498626 and "events"."event_id" > X\'e527fe8b0f64a38c6877f943a9e8841074056ba72aceb31a4c85e6d10b27095a\'))',
      )
    })

    it('replaces event based on event_pubkey, event_kind and event_deduplication', () => {
      const event: ParameterizedReplaceableEvent = {
        id: 'e527fe8b0f64a38c6877f943a9e8841074056ba72aceb31a4c85e6d10b27095a',
        pubkey: '55b702c167c85eb1c2d5ab35d68bedd1a35b94c01147364d2395c2f66f35a503',
        created_at: 1564498626,
        kind: 0,
        tags: [],
        [EventDeduplicationMetadataKey]: ['deduplication'],
        [ContextMetadataKey]: { remoteAddress: { address: '::1' } as any },
        content:
          '{"name":"ottman@minds.io","about":"","picture":"https://feat-2311-nostr.minds.io/icon/1002952989368913934/medium/1564498626/1564498626/1653379539"}',
        sig: 'd1de98733de2b412549aa64454722d9b66ab3c68e9e0d0f9c5d42e7bd54c30a06174364b683d2c8dbb386ff47f31e6cb7e2f3c3498d8819ee80421216c8309a9',
      }

      const query = repository.upsert(event).toString()

      expect(query).to.equal(
        'insert into "events" ("deleted_at", "event_content", "event_created_at", "event_deduplication", "event_id", "event_kind", "event_pubkey", "event_signature", "event_tags", "expires_at", "remote_address") values (NULL, \'{"name":"ottman@minds.io","about":"","picture":"https://feat-2311-nostr.minds.io/icon/1002952989368913934/medium/1564498626/1564498626/1653379539"}\', 1564498626, \'["deduplication"]\', X\'e527fe8b0f64a38c6877f943a9e8841074056ba72aceb31a4c85e6d10b27095a\', 0, X\'55b702c167c85eb1c2d5ab35d68bedd1a35b94c01147364d2395c2f66f35a503\', X\'d1de98733de2b412549aa64454722d9b66ab3c68e9e0d0f9c5d42e7bd54c30a06174364b683d2c8dbb386ff47f31e6cb7e2f3c3498d8819ee80421216c8309a9\', \'[]\', NULL, \'::1\') on conflict (event_pubkey, event_kind, event_deduplication) WHERE (event_kind = 0 OR event_kind = 3 OR event_kind = 41 OR (event_kind >= 10000 AND event_kind < 20000)) OR (event_kind >= 30000 AND event_kind < 40000) do update set "event_id" = X\'e527fe8b0f64a38c6877f943a9e8841074056ba72aceb31a4c85e6d10b27095a\',"event_created_at" = 1564498626,"event_tags" = \'[]\',"event_content" = \'{"name":"ottman@minds.io","about":"","picture":"https://feat-2311-nostr.minds.io/icon/1002952989368913934/medium/1564498626/1564498626/1653379539"}\',"event_signature" = X\'d1de98733de2b412549aa64454722d9b66ab3c68e9e0d0f9c5d42e7bd54c30a06174364b683d2c8dbb386ff47f31e6cb7e2f3c3498d8819ee80421216c8309a9\',"remote_address" = \'::1\',"expires_at" = NULL,"deleted_at" = NULL where ("events"."event_created_at" < 1564498626 or ("events"."event_created_at" = 1564498626 and "events"."event_id" > X\'e527fe8b0f64a38c6877f943a9e8841074056ba72aceb31a4c85e6d10b27095a\'))',
      )
    })
  })

  describe('upsertMany', () => {
    it('returns 0 when no events are provided', async () => {
      const result = await repository.upsertMany([])

      expect(result).to.equal(0)
    })

    it('applies NIP-01 tie-breaker in batch conflict condition', async () => {
      const thenStub = sandbox.stub().callsFake((onfulfilled) => Promise.resolve(onfulfilled({ rowCount: 1 })))
      const whereRawStub = sandbox.stub().returns({ then: thenStub })
      const mergeStub = sandbox.stub().returns({ whereRaw: whereRawStub })
      const onConflictStub = sandbox.stub().returns({ merge: mergeStub })
      const insertStub = sandbox.stub().returns({ onConflict: onConflictStub })
      const masterDbClientStub = sandbox.stub().returns({ insert: insertStub }) as unknown as DatabaseClient

      ;(masterDbClientStub as any).raw = sandbox.stub().returns('conflict-target')

      repository = new EventRepository(masterDbClientStub, rrDbClient)

      const event: Event = {
        id: 'e527fe8b0f64a38c6877f943a9e8841074056ba72aceb31a4c85e6d10b27095a',
        pubkey: '55b702c167c85eb1c2d5ab35d68bedd1a35b94c01147364d2395c2f66f35a503',
        created_at: 1564498626,
        kind: 0,
        tags: [],
        content: '{"name":"ottman@minds.io"}',
        sig: 'd1de98733de2b412549aa64454722d9b66ab3c68e9e0d0f9c5d42e7bd54c30a06174364b683d2c8dbb386ff47f31e6cb7e2f3c3498d8819ee80421216c8309a9',
        [ContextMetadataKey]: { remoteAddress: { address: '::1' } as any },
      }

      const result = await repository.upsertMany([event])

      expect(whereRawStub).to.have.been.calledOnceWithExactly('("events"."event_created_at" < "excluded"."event_created_at" or ("events"."event_created_at" = "excluded"."event_created_at" and "events"."event_id" > "excluded"."event_id"))')
      expect(result).to.equal(1)
    })
  })
})
