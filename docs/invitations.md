# Invitation links

**Optional, off by default.** ID and one-time password are and stay the normal way to help a customer; nothing about
them changes. An invitation link is an extra for customers who find it hard to download the right
program and to read out numbers. New in 0.7.1.

1. The technician clicks **Invite customer** in Tether, creates a link and sends it (mail, chat) or
   reads out the code.
2. The customer opens the link, downloads TetherQS and starts it.
3. Tether shows that the customer is ready, with the computer's name, ID and system. The technician
   asks for the computer name TetherQS shows and connects with one click.
4. The customer accepts the connection in TetherQS, as always.

An invitation gives no right. It carries no password, does not replace **Accept**, and changes
nothing about the policy, a minimum version or a blocked device.

## Switching it on

- **Without a policy** each technician decides: *Settings › Security › Invitation links*. While it is
  off, Tether shows nothing of invitations and sends no request about them.
- **With the policy** `connect.invitations` ([policy.md](policy.md#invitation-links-connectinvitations)) an
  administrator switches it on for everybody (**Locked**) or off for everybody (**Off**); the switch in Settings is then
  locked. With **Off** the relay refuses new invitations and ends open ones, and TetherQS does not
  offer to enter a code.
- Switching it off in Settings withdraws the technician's open invitations. Tether says how many could
  not be withdrawn, and names a server that did not say whether it holds any (not reachable, or the sign-in has
  ended); links still open there end by themselves when their time is over.

What it needs:

- **Relays of 0.7.1 or newer.** With an older one Tether says that the server is too old. Update the
  relays first, then the apps, then publish a policy with `connect.invitations`: an older relay
  refuses to store a policy with a feature it does not know.
- **A technician the relay knows**: in the team roster ([management.md](management.md#team)) or signed in
  ([sign-in.md](sign-in.md)). Without either nobody can create invitations.
- **TetherQS 0.7.1 or newer in the `stable` channel** of the relay. The page offers no older one, and
  the relay takes no invitation without it.
- The relay setting `HBBS_PEER_URL`; the default is right when tether-api and hbbs run on the same
  machine ([api.md](api.md#invitations)).

## For the technician

A link is valid for 1 hour (default), 4 or 24 hours and for **one** computer. The first TetherQS that
reports in with it takes it; opening the page does not use it up. *For whom* is a note on this computer
only and is not sent. Up to 20 invitations can be open per technician.

| Shown | Meaning |
| --- | --- |
| waiting | Nobody has used it. The link and code can be copied until Tether is closed (the relay does not have them); **Withdraw** makes the link invalid |
| ready | A computer has used it: name, ID, system, TetherQS version. A Windows notification tells it once (on a Mac: the message in the window and the number on **Invite customer**) |
| done | Connected, or put aside with **Not needed any more**. **Connect again** stays for 12 hours after its use |
| not used | Its time is over; it leaves the list after an hour |

If a server does not list its invitations, the dialog names it and says why. Tether asks a server it cannot
reach, or where the sign-in has expired, again every minute; one that does not know the technician, when the
dialog opens and after a sign-in.

**Ask for the computer name before you connect.** The relay can only say which computer used the link,
not who sits at it: whoever gets hold of the link first can use it. If the name differs, do not connect; create a new link and send it another
way. *Another computer tried to use this link later* is the same warning. *The link was opened again after
its use* is usually the customer or their mail program.

A session opened from an invitation is tied to the key of the computer that used it, also when it
reconnects. If another computer answers under that ID, Tether ends the session and says so; there is no **Try again** then.
It does not let a changed key in: a computer you know that answers with another key stops the window as always
([encryption.md](encryption.md#a-known-computer-with-another-key-10)), because the invitation's key comes from the relay.

If the customer has TetherQS open and nothing happens: they close it and start the downloaded file
again, enter the code under **I have an invitation code**, or read out ID and password.

## For the customer

The page is in German or English, after the browser's language.

- **Windows:** the page saves the file as `TetherQS-<code>.exe`. TetherQS takes the code from its own file name, also
  from `TetherQS-<code> (1).exe`. If the browser saved it under another name, the
  code on the page can be typed in.
- **Mac:** the page offers the published zip; the customer types the code. The page explains **Open Anyway**.
- **Phone or another system:** the page asks to open the link on the computer that needs help.

TetherQS reports the computer's name, system, version and ID to the relay, signed with its own key, and
says so in its window. ID and password stay visible above. It reports only when it is **Ready** and nothing
refuses sessions (while something does, only that reason is shown), gives up after 10 minutes when it is not Ready or a relay does not answer, and does not send the code of
an old file again.

Behind a proxy TetherQS uses the same routes as for everything else
([corporate-networks.md](corporate-networks.md)).

## Limits

- An invitation lives on the one relay that took it: while that relay is down it cannot be used.
  ID and password still work through the other relay.
- The link offers the plain TetherQS of the organisation, not a [custom app](quick-support.md#custom-apps-branded-downloads).
- Some mail programs and link scanners cut off the part after `#`. The page then asks for the code, which the
  technician can read out.
- The own design of the [download page](download-page.md) does not apply to the invitation page; its title is the
  policy's `customer.title`.

What is stored where: [api.md](api.md#invitations). What an invitation protects and what not:
[SECURITY.md](../SECURITY.md#invitation-links).
