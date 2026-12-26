# Redis

Nostream uses Redis as a cache layer, currently for rate limiting incoming requests. This document covers how to configure Redis to work with nostream, including the recommended ACL-based setup for production environments.

## Overview

Nostream uses Redis 7.0.5 (Alpine 3.16) and connects to it via the `redis` npm package (v4.5.1). Currently, Redis is used exclusively for rate limiting — throttling incoming requests from clients to prevent abuse.

The Redis client is initialized as a singleton instance in `src/cache/client.ts`, meaning a single connection is shared across the entire application. This connection is wrapped by a `RedisAdapter` which exposes only the specific Redis operations
nostream needs.

Rate limiting is implemented using a sliding window strategy, which uses Redis sorted sets to track request timestamps. This allows nostream to accurately enforce rate limits over a rolling time window rather than a fixed one, preventing clients from bursting requests at window boundaries.

When Redis is temporarily unavailable, nostream keeps serving the relay and admin HTTP endpoints and treats rate-limiter Redis failures as fail-closed (events are rejected as rate-limited when the backend cannot be consulted). Admin health degrades accordingly (`redis.ok=false`), so operators can detect and recover Redis without taking the relay offline.

## Requirements

- Redis 6.0 or higher (for ACL support)
- Nostream ships with Redis 7.0.5 (Alpine) by default via Docker Compose

If you are using your own Redis instance instead of the one provided by Docker Compose, ensure it is running Redis 6.0 or higher to take advantage of the ACL configuration described in this document.

## Configuration

### Default Setup

By default, nostream connects to Redis using a single password on the default user via the `--requirepass` flag. This is configured in `docker-compose.yml`:

```yaml
command: redis-server --loglevel warning --requirepass nostr_ts_relay
```

While this works, it grants the connecting user full access to all Redis commands which is not recommended for production environments.

Nostream reads the Redis connection details from the following environment variables:

```
REDIS_URI=redis://default:nostr_ts_relay@localhost:6379

# or individually:
REDIS_HOST=localhost
REDIS_PORT=6379
REDIS_USER=default
REDIS_PASSWORD=nostr_ts_relay
```

### ACL Setup (Recommended)

Redis ACL (Access Control List), introduced in Redis 6.0, allows you to create restricted users that can only execute specific commands. This is recommended for production environments as it follows the principle of least privilege — nostream only gets access to the commands it actually needs.

#### Required Commands

Nostream uses the following Redis commands internally:

| Command | Used For |
|---|---|
| `EXISTS` | Checking if a key exists |
| `GET`, `SET`, `DEL` | Reading, storing and deleting cached values, counters and trust state |
| `EXPIRE`, `PEXPIRE` | Setting expiry on rate-limit windows and cached keys |
| `ZADD`, `ZRANGE`, `ZREMRANGEBYSCORE`, `ZREMRANGEBYRANK`, `ZSCORE` | Sorted sets for sliding-window rate limits, moderation stats and peering stats |
| `ZINCRBY`, `ZREVRANGE`, `ZUNIONSTORE` | Moderation rate-limit stats |
| `HGET`, `HSET`, `HGETALL`, `HINCRBY` | Hash fields for the EWMA rate limiter and peering request stats |
| `SADD`, `SREM`, `SMEMBERS` | Set membership for the peering request index |
| `SCRIPT LOAD`, `EVALSHA` | Loading and running the Lua scripts (rate limiting, statistics and trust notifications) |
| `PING` | Redis health checks |
| `XADD`, `XREAD`, `XINFO STREAM` | Relay broadcast stream, when `RELAY_BROADCAST_FANOUT` is enabled |

The Lua scripts run some of these commands themselves (for example `HGET`/`HSET` in the EWMA
limiter and `ZSCORE`/`PEXPIRE` in the sliding-window limiter), so the ACL user must be granted those
commands as well. `+SCRIPT` permits `SCRIPT LOAD`. `XADD`, `XREAD` and `XINFO` are needed only
when relay broadcast fan-out is enabled.

#### Example Configuration

**Using redis.conf:**

Add the following to your `redis.conf`:

```conf
aclfile /etc/redis/users.acl
```

Then create `/etc/redis/users.acl` with the following:

```
user nostream on >your_password ~* &* +EXISTS +GET +SET +DEL +EXPIRE +PEXPIRE +ZADD +ZRANGE +ZREMRANGEBYSCORE +ZREMRANGEBYRANK +ZSCORE +ZINCRBY +ZREVRANGE +ZUNIONSTORE +HGET +HSET +HGETALL +HINCRBY +SADD +SREM +SMEMBERS +SCRIPT +EVALSHA +PING +XADD +XREAD +XINFO
```

**Using redis-cli:**

You can also set the ACL rule directly via `redis-cli`:

```bash
ACL SETUSER nostream on >your_password ~* &* +EXISTS +GET +SET +DEL +EXPIRE +PEXPIRE +ZADD +ZRANGE +ZREMRANGEBYSCORE +ZREMRANGEBYRANK +ZSCORE +ZINCRBY +ZREVRANGE +ZUNIONSTORE +HGET +HSET +HGETALL +HINCRBY +SADD +SREM +SMEMBERS +SCRIPT +EVALSHA +PING +XADD +XREAD +XINFO
```

Verify the user was created correctly:

```bash
ACL GETUSER nostream
```

**Updating docker-compose.yml:**

Replace the default `--requirepass` flag with the ACL file approach:

```yaml
nostream-cache:
    image: redis:7.0.5-alpine3.16
    container_name: nostream-cache
    volumes:
        - cache:/data
        - ./redis.conf:/usr/local/etc/redis/redis.conf
        - ./users.acl:/etc/redis/users.acl
    command: redis-server /usr/local/etc/redis/redis.conf
    networks:
      default:
    restart: always
    healthcheck:
      test: [ "CMD", "redis-cli", "-u", "redis://nostream:your_password@localhost:6379", "ping" ]
      interval: 1s
      timeout: 5s
      retries: 5
```

Then update your `.env` file:

```
REDIS_URI=redis://nostream:your_password@localhost:6379
```

### Sharing one Redis between relays

Set `REDIS_KEY_PREFIX` to give each relay its own key space in a shared Redis. The prefix goes in front of
every key the relay reads or writes, including the keys its scripts touch and the broadcast stream
(`RELAY_BROADCAST_STREAM_KEY`). It is used exactly as written, so include a separator:

```
REDIS_KEY_PREFIX=relay-a:
```

With a prefix set, an ACL can confine each relay's user to its own keys by replacing `~*` with the prefix:

```
user relay-a on >relay_a_password ~relay-a:* &* +EXISTS +GET +SET +DEL +EXPIRE +PEXPIRE +ZADD +ZRANGE +ZREMRANGEBYSCORE +ZREMRANGEBYRANK +ZSCORE +ZINCRBY +ZREVRANGE +ZUNIONSTORE +HGET +HSET +HGETALL +HINCRBY +SADD +SREM +SMEMBERS +SCRIPT +EVALSHA +PING +XADD +XREAD +XINFO
user relay-b on >relay_b_password ~relay-b:* &* +EXISTS +GET +SET +DEL +EXPIRE +PEXPIRE +ZADD +ZRANGE +ZREMRANGEBYSCORE +ZREMRANGEBYRANK +ZSCORE +ZINCRBY +ZREVRANGE +ZUNIONSTORE +HGET +HSET +HGETALL +HINCRBY +SADD +SREM +SMEMBERS +SCRIPT +EVALSHA +PING +XADD +XREAD +XINFO
```

Changing the prefix of an existing relay starts it on an empty key space: rate-limit windows and the other
state under the old keys are no longer read. Most of them expire; delete the rest if you no longer need them.

## Troubleshooting

**NOAUTH Authentication required**

Redis is requiring authentication but no password was provided. Ensure your `REDIS_URI` or `REDIS_PASSWORD` environment variables are set correctly.

**WRONGPASS invalid username-password pair**

The username or password provided is incorrect. Double check your `REDIS_USER` and `REDIS_PASSWORD` environment variables match what was configured in your ACL setup.

**NOPERM this user has no permissions to run the command**

The Redis user does not have permission to run a specific command. Ensure the ACL rule grants every command listed under [Required Commands](#required-commands), including the commands run inside the Lua scripts and `PING`.

**Connection refused (ECONNREFUSED)**

Redis is not running or is not reachable at the configured host and port. Verify:
- Redis is running (`docker ps` if using Docker)
- `REDIS_HOST` and `REDIS_PORT` are correct
- No firewall is blocking the connection
