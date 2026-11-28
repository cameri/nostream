Feature: Aborting a subscription does not strand a database connection

  A REQ's stored-events read is a knex stream over a pg cursor, so ending it early (CLOSE, or a
  socket that goes away mid-read) has to give its pooled connection back. When it did not, each
  aborted read cost the worker a connection and the pool filled until every subscription hung
  (#1243). Unit tests cover the wrapper's control flow against a fake of knex; this scenario is
  the property itself, against a real pool.

  Scenario: Subscriptions closed before their stored events arrive
    Given someone called Alice
    When Alice opens and closes 25 subscriptions at once
    Then no pooled database connection is in use
    And no database backend is left active
