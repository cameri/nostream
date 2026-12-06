import { PeeringSyncWorker } from '../app/peering-sync-worker'
import { getMasterDbClient, getReadReplicaDbClient } from '../database/client'
import { Nip05VerificationRepository } from '../repositories/nip05-verification-repository'
import { UserRepository } from '../repositories/user-repository'
import { UserSubscriptionRepository } from '../repositories/user-subscription-repository'
import { PeeringSyncStateStore } from '../utils/peering-sync-state'
import { createAdminOpsCacheAdapter } from './admin-ops-cache-adapter-factory'
import { createEventRepository } from './event-repository-factory'
import { getCache } from './message-handler-factory'
import { createPeeringBuyerService } from './peering-buyer-service-factory'
import { createSettings } from './settings-factory'
import { wotGraphServiceFactory } from './wot-graph-service-factory'

export const peeringSyncWorkerFactory = () => {
  const cache = createAdminOpsCacheAdapter()
  const dbClient = getMasterDbClient()
  const eventRepository = createEventRepository(dbClient, getReadReplicaDbClient())
  const userRepository = new UserRepository(dbClient, eventRepository)

  return new PeeringSyncWorker(process, createSettings, eventRepository, {
    ...(cache ? { opsCache: cache, stateStore: new PeeringSyncStateStore(cache) } : {}),
    userRepository,
    // The live feed has to clear the same admission policy as a local EVENT.
    nip05VerificationRepository: new Nip05VerificationRepository(dbClient),
    admissionCache: getCache(),
    wotGraphService: wotGraphServiceFactory(getCache(), eventRepository, createSettings),
    userSubscriptionRepository: new UserSubscriptionRepository(dbClient),
    buyerService: createPeeringBuyerService(),
  })
}
