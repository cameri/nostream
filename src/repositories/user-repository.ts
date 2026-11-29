import { isEmpty, pickBy, prop } from 'ramda'
import { DatabaseClient, Pubkey } from '../@types/base'
import { DBUser, User } from '../@types/user'
import { fromBuffer, fromDBUser, toBuffer } from '../utils/transform'
import { IEventRepository, IUserRepository } from '../@types/repositories'
import { createLogger } from '../factories/logger-factory'

const logger = createLogger('user-repository')

export class UserRepository implements IUserRepository {
  public constructor(
    private readonly dbClient: DatabaseClient,
    private readonly eventRepository: IEventRepository,
  ) {}

  public async findByPubkey(pubkey: Pubkey, client: DatabaseClient = this.dbClient): Promise<User | undefined> {
    logger('find by pubkey: %s', pubkey)
    const [dbuser] = await client<DBUser>('users').where('pubkey', toBuffer(pubkey)).select()

    if (!dbuser) {
      return
    }

    return fromDBUser(dbuser)
  }

  public async upsert(user: Partial<User>, client: DatabaseClient = this.dbClient): Promise<number> {
    logger('upsert: %o', user)

    const date = new Date()

    // A new row starts from the stored events, so creating it cannot lift a request to vanish.
    const isVanished = user.isVanished ?? (await this.eventRepository.hasActiveRequestToVanish(user.pubkey, client))

    const row = {
      pubkey: toBuffer(user.pubkey),
      is_admitted: user.isAdmitted ?? false,
      is_vanished: isVanished,
      tos_accepted_at: user.tosAcceptedAt,
      updated_at: date,
      created_at: date,
    }

    // An existing row takes only the fields the caller supplied.
    const changes: Record<string, unknown> = pickBy((value) => value !== undefined, {
      is_admitted: user.isAdmitted,
      is_vanished: user.isVanished,
      tos_accepted_at: user.tosAcceptedAt,
    })

    const insert = client<DBUser>('users').insert(row).onConflict('pubkey')
    const query = isEmpty(changes) ? insert.ignore() : insert.merge({ ...changes, updated_at: date })

    return query.then(prop('rowCount') as () => number)
  }

  /**
   * Returns vanish state from users.is_vanished. A missing row is created from the stored events,
   * and a row another writer created first is left as it is.
   */
  public async isVanished(pubkey: Pubkey, client: DatabaseClient = this.dbClient): Promise<boolean> {
    const existing = await this.findByPubkey(pubkey, client)
    if (existing) {
      return existing.isVanished
    }

    await this.upsert({ pubkey }, client)

    const created = await this.findByPubkey(pubkey, client)
    if (!created) {
      throw new Error(`users row for ${pubkey} is missing after it was created`)
    }

    return created.isVanished
  }

  public setVanished(pubkey: Pubkey, vanished: boolean, client: DatabaseClient = this.dbClient): Promise<number> {
    return this.upsertVanishState(pubkey, vanished, client)
  }

  private upsertVanishState(pubkey: Pubkey, isVanished: boolean, client: DatabaseClient): Promise<number> {
    logger('upsert vanish state for %s: %o', pubkey, isVanished)
    const date = new Date()

    const query = client<DBUser>('users')
      .insert({
        pubkey: toBuffer(pubkey),
        is_admitted: false,
        balance: 0n,
        is_vanished: isVanished,
        created_at: date,
        updated_at: date,
      })
      .onConflict('pubkey')
      .merge({
        is_vanished: isVanished,
        updated_at: date,
      })

    return {
      then: <T1, T2>(
        onfulfilled: (value: number) => T1 | PromiseLike<T1>,
        onrejected: (reason: any) => T2 | PromiseLike<T2>,
      ) => query.then(prop('rowCount') as () => number).then(onfulfilled, onrejected),
      catch: <T>(onrejected: (reason: any) => T | PromiseLike<T>) => query.catch(onrejected),
      toString: (): string => query.toString(),
    } as Promise<number>
  }

  public async getBalanceByPubkey(pubkey: Pubkey, client: DatabaseClient = this.dbClient): Promise<bigint> {
    logger('get balance for pubkey: %s', pubkey)

    const [user] = await client<DBUser>('users').select('balance').where('pubkey', toBuffer(pubkey)).limit(1)

    if (!user) {
      return 0n
    }

    return BigInt(user.balance)
  }

  /**
   * Pubkeys of the admitted members, in a stable order, at most `limit`. Users who asked to vanish are left
   * out: they cannot publish, and they asked not to be shown.
   */
  public async findAdmittedPubkeys(limit: number, client: DatabaseClient = this.dbClient): Promise<Pubkey[]> {
    logger('find admitted pubkeys (limit %d)', limit)

    const rows = await client<DBUser>('users')
      .select('pubkey')
      .where('is_admitted', true)
      .andWhere('is_vanished', false)
      .orderBy('pubkey', 'asc')
      .limit(limit)

    return rows.map((row) => fromBuffer(row.pubkey))
  }

  // Targeted update instead of upsert so admission revocation cannot clobber
  // unrelated columns (is_vanished, tos_accepted_at) on the existing row.
  public async revokeAdmission(pubkey: Pubkey, client: DatabaseClient = this.dbClient): Promise<number> {
    logger('revoke admission: %s', pubkey)

    const result = await client<DBUser>('users')
      .where('pubkey', toBuffer(pubkey))
      .update({
        is_admitted: false,
        updated_at: new Date(),
      })

    return typeof result === 'number' ? result : 0
  }

  public async admitUser(pubkey: Pubkey, admittedAt: Date, client?: DatabaseClient): Promise<void> {
    logger('admit user: %s at %s', pubkey, admittedAt)

    const admit = (executor: DatabaseClient) =>
      executor.raw('select admit_user(?, ?)', [toBuffer(pubkey), admittedAt.toISOString()])

    try {
      // admit_user() opens with PERFORM ASSERT_SERIALIZED(), so it has to run
      // inside a serializable transaction: on the default read-committed
      // connection Postgres raises SN_NOT_SERIALIZABLE and every join request
      // fails. Callers that already hold a transaction pass their own client.
      if (client) {
        await admit(client)
        return
      }

      await this.dbClient.transaction((trx) => admit(trx), { isolationLevel: 'serializable' })
    } catch (error) {
      logger.error('Unable to admit user. Reason:', error)

      throw error
    }
  }
}
