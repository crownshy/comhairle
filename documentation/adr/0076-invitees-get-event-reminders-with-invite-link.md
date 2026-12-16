# ADR-0076: Invitees get the event reminder with an invite link

**Status:** proposed
**Date:** 2026-12-16

## Context

Event reminders were only scheduled when someone registered. Since accepting an invite is
what registers someone (ADR-0067), people invited by email who had not accepted got nothing
between the invite and the event. They need reminding until they accept or the event starts.

The event reminder email is configurable per event through `email_template_config`. A
separate reminder template for invitees would mean admins setting up two near-identical
configs for every event.

## Decision

**1. Reminders are scheduled when the invite is created.** `create_event_invite` schedules
`EventInviteReminder`s 24 hours and 2 hours before the event, after the invite email is sent.
Someone who ignores an invite triggers nothing later, so the reminders cannot wait for an
action.

**2. One set of invite reminders per email and event.** Inviting the same email to the same
event again replaces any pending invite reminders with ones tied to the newest invite
(`replace_event_invite_reminders`). Emails are compared in lowercase. Sent reminders are
kept. Skipping duplicates instead would leave someone with no reminders if their earlier
invite was rejected or expired.

**3. Whether to send is decided at send time.** A reminder is skipped if its invite is no
longer pending, or if a user with that email is registered for the event. Accepting an invite
registers the person and schedules the attendee reminders, so nobody gets both. Nothing is
deleted when an invite is accepted. A skipped reminder is marked `skipped`, so the
`scheduled_email` table shows what was sent and what no longer applied.

**4. Invitees get the attendee reminder email with a different link.** Both reminders render
the `EventReminder` template with the event's email template config, so admins configure the
reminder once. Attendees get a link to the live event, with an access token when the event
uses email link login. Invitees get a link to the invite page, where accepting registers them.

## Consequences

- The reminder copy an admin writes is read by people who have not registered yet. Wording
  such as "you're registered" will be wrong for invitees, so the copy has to suit both.
- Invitees also get the calendar attachment, so they can add the event to their calendar
  without accepting.
- Moving an event shifts pending invite reminders along with attendee reminders. Deleting
  the event deletes them.
- `mailer_send` reports whether it sent or skipped, and the worker records the status. Any
  future scheduled email type with send-time conditions can use `skipped` the same way.
- Two invites to the same email created at the same moment could both insert reminders,
  because nothing enforces uniqueness in the database. This is rare enough to accept.
- For an event less than 24 hours away, the 24 hour reminder's send time is already past. The
  worker never picks it up and it stays `pending`.
