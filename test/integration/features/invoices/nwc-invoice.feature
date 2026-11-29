@nwc-invoice
Feature: NWC invoice integration

  Scenario: creates invoice via HTTP with NWC processor
    Given NWC payments are enabled with URI scheme "nostr+walletconnect"
    And NWC wallet service make_invoice responds with a pending invoice
    When I request an admission invoice for pubkey "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    Then the invoice request response status is 200
    And an NWC invoice is stored as pending for pubkey "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"

  Scenario: returns 500 on NWC reply timeout
    Given NWC payments are enabled with URI scheme "nostr+walletconnect"
    And NWC reply timeout is set to 75 milliseconds
    And NWC wallet service make_invoice never responds
    When I request an admission invoice for pubkey "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
    Then the invoice request response status is 500
    And no invoice is stored for pubkey "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"

  Scenario: accepts legacy nostrwalletconnect URI
    Given NWC payments are enabled with URI scheme "nostrwalletconnect"
    And NWC wallet service make_invoice responds with a pending invoice
    When I request an admission invoice for pubkey "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
    Then the invoice request response status is 200
    And an NWC invoice is stored as pending for pubkey "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"

  # The subscription fixture's own teardown removes the subscriber it creates.
  @subscription-plan-change
  Scenario: a renewal invoice leaves the subscriber admitted and vanished
    Given NWC payments are enabled with URI scheme "nostr+walletconnect"
    And the relay sells the plans "basic" at 21000 sats and "pro" at 100000 sats
    And NWC wallet service make_invoice responds with a pending invoice
    And a subscriber has a running "basic" plan that ends in 10 days
    And the subscriber has requested to vanish
    When I request a "basic" plan invoice for the subscriber
    Then the invoice request response status is 200
    And the subscriber is still admitted and vanished

  Scenario: an invoice for a pubkey without a users row keeps its stored request to vanish
    Given someone called Alice
    And Alice sends a request_to_vanish event
    And the relay has no users row for Alice
    And NWC payments are enabled with URI scheme "nostr+walletconnect"
    And NWC wallet service make_invoice responds with a pending invoice
    When I request an admission invoice for Alice
    Then the invoice request response status is 200
    And the relay has a users row for Alice that is vanished
    And Alice drafts a text_note event with content "still gone"
    Then Alice sends their last draft event unsuccessfully because "blocked: request to vanish active for pubkey"
