import ora from 'ora'

import { runCommand, runCommandWithOutput } from '../utils/process'
import { runStart } from './start'
import { runStop } from './stop'

// `git stash -u` takes every untracked file that is not ignored, and nginx/ssl is neither tracked nor ignored: it holds
// the certificates the nginx compose file mounts, private keys included. Git keeps a stashed file as an object that any
// local account can read, and restoring it creates the file with the default mode, so a key that was readable by its
// owner only would not be afterwards. The directory is left where it is, and the paths are anchored at the top of the
// repository so the command does not depend on the directory it runs in.
export const STASH_ARGS = ['stash', 'push', '-u', '-m', 'nostream-cli-update', '--', ':/', ':(top,exclude)nginx/ssl']

// wasStashCreated() reads git's own message, which git translates, so the command runs in the C locale. In another one
// "nothing to stash" would read as a stash that was made, and the pop after the pull would restore an older stash or fail.
export const STASH_ENV = { LC_ALL: 'C' }

const wasStashCreated = (output: string): boolean => {
  return !output.includes('No local changes to save')
}

export const runUpdate = async (passthrough: string[]): Promise<number> => {
  const spinner = ora('Updating relay...').start()

  let code = await runStop({ all: true }, [])
  if (code !== 0) {
    spinner.fail('Update failed while stopping relay')
    return code
  }

  const stashResult = await runCommandWithOutput('git', STASH_ARGS, { env: STASH_ENV })
  if (!stashResult.ok) {
    spinner.fail(
      stashResult.ok === false && stashResult.reason === 'not-found'
        ? 'Update failed: git is not installed'
        : 'Update failed while stashing local changes',
    )
    return 1
  }
  if (stashResult.code !== 0) {
    spinner.fail('Update failed while stashing local changes')
    return stashResult.code
  }

  const stashOutput = `${stashResult.stdout}\n${stashResult.stderr}`
  const stashCreated = wasStashCreated(stashOutput)

  code = await runCommand('git', ['pull'])
  if (code !== 0) {
    if (stashCreated) {
      const restoreCode = await runCommand('git', ['stash', 'pop'])
      if (restoreCode === 0) {
        spinner.fail('Update failed while pulling latest changes. Restored stashed local changes.')
        return code
      }

      spinner.fail(
        'Update failed while pulling latest changes, and restoring stashed local changes also failed. Run `git stash list` then `git stash pop` manually.',
      )
      return restoreCode
    }

    spinner.fail('Update failed while pulling latest changes.')
    return code
  }

  if (stashCreated) {
    code = await runCommand('git', ['stash', 'pop'])
    if (code !== 0) {
      spinner.fail('Update pulled latest changes, but reapplying stashed changes failed')
      return code
    }
  }

  code = await runStart({}, passthrough)
  if (code !== 0) {
    spinner.fail('Update finished pull, but restart failed')
    return code
  }

  spinner.succeed('Relay updated and restarted')
  return 0
}
