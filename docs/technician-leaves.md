# A technician leaves

Do these steps on the day a technician leaves. They need a key holder with Tether Manage (steps 1 and 2)
and, for some computers, access to the unattended hosts (step 3).

**What each step does.** The team decides who sees the device list, the shared tags and the session history. The
[access list](management.md#who-may-connect-to-which-computer) (from 1.0) decides whose app a computer lets in.
Step 1 removes the technician from both. Where the access list does not decide, a password the technician knows still
opens the computer, and somebody there can still click Accept. This is so

- without an access list,
- on computers with a version before 1.0, which check nothing,
- where **Who gets in** is **Everybody, as before**.

These computers need steps 2 and 3 as well.

## 1. Remove the technician

1. Tether Manage → **Team**.
2. Click the bin at the end of the technician's row (**Remove …**).
3. Under **Entries to remove** tick the person's other devices too. Every app has its own entry: one that is
   forgotten keeps its access. Compare the fingerprints, because a similar name can be somebody else.
4. Click **Remove and publish**. This takes the entries out of the team and the access list and publishes both.
   If the window lists something else that would be published too, for example an unknown key, or warns that no key
   for everything is left, read it before you tick the box.
5. Check the result of every relay. A relay that did not get it still lets the technician into the
   team: publish again when it answers.
6. Read **Still to do by hand** in the same window. It lists the computers where a known password is still
   enough: use it for step 3. When a relay did not answer, the window says so and the list is incomplete: open
   **Team** again later. Two IDs in one line mean that the relays know different keys for the computer, and one ID may
   be made up. The list rests on what the computers report through the relays, which is no proof. If
   you do not trust the person, change every password they knew.
7. If the person signs in with the organisation's account: disable the account there, and add its object id to
   the **Deny list** ([sign-in.md](sign-in.md)). Disabling the account alone does not close the computers.

A computer gets the new list at its next policy check, normally within 15 minutes, or earlier when a listed colleague
connects to it. It then

| Who gets in (setting of the computer) | does this with the removed technician |
| --- | --- |
| **Only listed staff** | refuses them, whatever password they know. A running session ends |
| **Listed staff; others after Accept** | treats them like a stranger: the password is not enough, somebody has to click Accept. A running session ends unless somebody there had clicked Accept for it |
| **Everybody, as before** | lets them in with the password, without "Verified" on the card |

**Devices** shows the list each computer reports. A computer that is switched off gets it when it
is back.

If you ever restore a relay from a backup, open **Team** again afterwards: the backup can still hold
the old documents. If the technician is listed again, remove them first. Then publish again, also when only a
line says that a relay serves another document. Computers keep the newer access list they have.

## 2. Attended computers: allow Accept only

Not needed where the access list says **Listed staff; others after Accept** or **Only listed staff**.

On other computers where somebody is in front of the screen, that person should click Accept for every
session. Then a known password is of no use.

1. Tether Manage → **Policy** → **Draft editor**.
2. Computers without a user need another rule (step 3), so put them in a group first:
   **New group** with the profile Technician, then choose this group for each of them under
   **Devices**, column *Group*.
3. Open the **Technician** profile. Set **How incoming sessions are approved**
   (`security.approve-mode`) to **Locked** with the value `click`.
4. In the group of the unattended computers set the same feature to **Locked** with the value
   `password`. Without this nobody can reach them any more.
5. If your customers use TetherQS, set the feature in the **Customer** profile to **Locked**, `click`
   as well.
6. Click **Publish…**, read the changes and click **Publish**.

On the computers, Settings → **Security** → **How others get in** now shows **Accept only** and
cannot be changed there.

A computer uses the new policy after its next policy check. Under **Devices** you see which policy
serial each computer has.

## 3. Unattended hosts: change every password the technician knew

Needed on the computers that step 1 lists under **Still to do by hand**. On computers that report
**Only listed staff** a known password alone opens nothing; change it there when you next have the chance, because it
would count again if the setting were ever relaxed.

There is no central way to change these passwords. Do this on each host, for example in a Tether
session:

1. Open Tether on the host → Settings → **Unattended access**.
2. **Permanent password**: type a new one twice and click **Set password**. Use a different password
   for each host.
3. **Accepted passwords**: choose **Permanent**, so that the one-time password on the screen does
   not work as well.
4. **Two-factor authentication** on the same page: if the technician has this host in their
   authenticator app, turn it off and set it up again.
5. Connect once with the new password to check it.

A new password does not end a session that is already running. End open sessions on the host.

Somebody who was administrator on a computer can have left other ways in there, outside Tether too. Set up a
computer again if you no longer trust it.

## 4. Also check

- **Tether Manage:** did the technician have the key backup and its passphrase, or a PC with Tether
  Manage? Then they can still sign policies, access lists and updates. Changing the passphrase does not help
  against a copy: you need new keys, see [Keys](management.md#keys).
- **Computers and Windows accounts:** take back the technician's PC and change the Windows, admin and
  VPN passwords they knew. This is outside Tether.
- **Custom apps:** a private download link works until it expires. **Custom apps** → **Revoke** ends
  it at once; apps already downloaded keep working.
- **Session list:** look at **Sessions** in Tether Manage for connections after the last working day.
