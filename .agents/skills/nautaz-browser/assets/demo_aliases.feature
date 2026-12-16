@demo
Feature: Project aliases, a shared space per Rule and secrets in a plan (spec 031)
  # Targets scripts/demo_fixture.py. The user exports NAUTAZ_SECRET_PASSWORD and
  # NAUTAZ_SECRET_PIN in their shell first (any value), then runs with the aliases:
  #   nautaz gherkin demo_aliases.feature --steps steps.nautaz.json \
  #     --base-url http://127.0.0.1:8765 --step-timeout 9000

  Background:
    Given a clean space of 1024 by 700

  @shared-space
  Rule: One signed-in session for every scenario of this Rule
    Background:
      Given I sign in as "a@example.test" with secret PASSWORD

    Scenario: The session is open
      Then I see "Signed in as a@example.test"

    Scenario: The same space keeps the session cookie
      When I navigate to "/session"
      Then I see "session=a@example.test"

  Rule: Each scenario gets a clean space
    Scenario: A clean space has no session
      When I navigate to "/session"
      Then I see "session=none"

    Scenario: Notes in a contenteditable field
      Given the fixture app at "/notes"
      When I write the note "hello world" in "Comment"
      Then I see "Echo: hello world"

    Scenario: Secrets inside a JSON plan
      Given the fixture app at "/secret-form"
      When I click "Password"
      And I run the plan:
        ```json
        {"steps": [
          {"op": "type", "text": "${secret_PASSWORD}"},
          {"op": "press", "key": "Tab"},
          {"op": "type", "text": "${secret_PIN}"}
        ]}
        ```
      And I click the button "Send"
      Then I see "Received password (13 chars) and PIN (8 chars)"
