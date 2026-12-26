import { ICacheAdapter } from '../@types/adapters'
import { CacheClient } from '../@types/cache'
import { getCacheKeyPrefix } from '../cache/client'
import { createLogger } from '../factories/logger-factory'

const logger = createLogger('redis-adapter')

export class RedisAdapter implements ICacheAdapter {
  private connection: Promise<void>

  private scriptShas: Map<string, string> = new Map()

  public constructor(
    private readonly client: CacheClient,
    private readonly keyPrefix: string = getCacheKeyPrefix(),
  ) {
    this.connection = client.isOpen ? Promise.resolve() : client.connect()

    this.connection.catch((error) => this.onClientError(error))

    this.client
      .on('connect', () => logger('connecting'))
      .on('ready', () => logger('connected'))
      .on('error', (error) => this.onClientError(error))
      .on('reconnecting', () => {
        logger('reconnecting')
        this.connection = new Promise((resolve, reject) => {
          const cleanup = () => {
            this.client.removeListener('ready', onReady)
            this.client.removeListener('error', onError)
          }

          const onError = (error: Error) => {
            cleanup()
            reject(error)
          }

          const onReady = () => {
            cleanup()
            resolve()
          }

          this.client.once('ready', onReady)

          this.client.once('error', onError)
        })
      })
  }

  /** Every key goes through here, scripts' KEYS included, so REDIS_KEY_PREFIX reaches all of them. */
  private prefixKey(key: string): string {
    return this.keyPrefix + key
  }

  private onClientError(error: Error) {
    logger.error('Unable to connect to Redis.', error)
    // throw error
  }

  public async hasKey(key: string): Promise<boolean> {
    await this.connection
    logger('has %s key', key)
    return (await this.client.exists(this.prefixKey(key))) > 0
  }

  public async getKey(key: string): Promise<string> {
    await this.connection
    logger('get %s key', key)
    return this.client.get(this.prefixKey(key))
  }

  public async setKey(key: string, value: string, expirySeconds?: number): Promise<boolean> {
    await this.connection
    logger('set %s key', key)
    if (typeof expirySeconds === 'number') {
      return 'OK' === (await this.client.set(this.prefixKey(key), value, { EX: expirySeconds }))
    }
    return 'OK' === (await this.client.set(this.prefixKey(key), value))
  }

  public async setKeyIfNotExists(key: string, value: string, expirySeconds?: number): Promise<boolean> {
    await this.connection
    logger('set nx %s key', key)
    if (typeof expirySeconds === 'number') {
      return 'OK' === (await this.client.set(this.prefixKey(key), value, { EX: expirySeconds, NX: true }))
    }
    return 'OK' === (await this.client.set(this.prefixKey(key), value, { NX: true }))
  }

  public async removeRangeByScoreFromSortedSet(key: string, min: number, max: number): Promise<number> {
    await this.connection
    logger('remove %d..%d range from sorted set %s', min, max, key)
    return this.client.zRemRangeByScore(this.prefixKey(key), min, max)
  }

  public async removeRangeByRankFromSortedSet(key: string, start: number, stop: number): Promise<number> {
    await this.connection
    logger('remove rank %d..%d from sorted set %s', start, stop, key)
    return this.client.zRemRangeByRank(this.prefixKey(key), start, stop)
  }

  public async getRangeFromSortedSet(key: string, min: number, max: number): Promise<string[]> {
    await this.connection
    logger('get %d..%d range from sorted set %s', min, max, key)
    return this.client.zRange(this.prefixKey(key), min, max)
  }

  public async setKeyExpiry(key: string, expiry: number): Promise<void> {
    await this.connection
    logger('expire at %d from sorted set %s', expiry, key)
    await this.client.expire(this.prefixKey(key), expiry)
  }

  public async addToSortedSet(key: string, set: Record<string, string>): Promise<number> {
    await this.connection
    logger('add %o to sorted set %s', set, key)
    const members = Object.entries(set).map(([value, score]) => ({ score: Number(score), value }))

    return this.client.zAdd(this.prefixKey(key), members)
  }

  public async deleteKey(key: string): Promise<number> {
    await this.connection
    logger('delete %s key', key)
    return this.client.del(this.prefixKey(key))
  }

  public async getHKey(key: string, field: string): Promise<string> {
    await this.connection
    logger('get %s field for key %s', field, key)
    return (await this.client.hGet(this.prefixKey(key), field)) ?? ''
  }

  public async setHKey(key: string, fields: Record<string, string>): Promise<boolean> {
    await this.connection
    logger('set %s key', key)
    return (await this.client.hSet(this.prefixKey(key), fields)) >= 0
  }

  public async addToSet(key: string, members: string[]): Promise<number> {
    await this.connection
    logger('add %o to set %s', members, key)
    return this.client.sAdd(this.prefixKey(key), members)
  }

  public async getSetMembers(key: string): Promise<string[]> {
    await this.connection
    logger('get members of set %s', key)
    return this.client.sMembers(this.prefixKey(key))
  }

  private isNoScriptError(error: unknown): boolean {
    if (!error || typeof error !== 'object') {
      return false
    }

    const candidate = error as { code?: string; message?: string }
    return candidate.code === 'NOSCRIPT' || (candidate.message?.includes('NOSCRIPT') ?? false)
  }

  public async eval(script: string, keys: string[], args: string[]): Promise<unknown> {
    await this.connection

    const runEvalSha = async (): Promise<unknown> => {
      if (!this.scriptShas.has(script)) {
        const sha = await this.client.scriptLoad(script)
        this.scriptShas.set(script, sha)
      }

      return this.client.evalSha(this.scriptShas.get(script)!, {
        keys: keys.map((key) => this.prefixKey(key)),
        arguments: args,
      })
    }

    try {
      return await runEvalSha()
    } catch (error) {
      if (!this.isNoScriptError(error)) {
        throw error
      }

      this.scriptShas.delete(script)
      return runEvalSha()
    }
  }
}
