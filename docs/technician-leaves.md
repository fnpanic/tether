# A technician leaves

Do these steps on the day a technician leaves. They need Tether Manage (steps 1 and 2) and access to
the unattended hosts (step 3).

**Why the team alone is not enough:** the team roster decides who sees the device list, the shared
tags and the session history. It does not decide who may connect. Anyone with a Tether app built for
your relay can connect to a computer when they know its ID and password, or when somebody there
clicks Accept. So the passwords must change too.

## 1. Remove the technician from the team

1. Tether Manage → **Team**.
2. Click the bin at the end of the technician's row (**Remove …**).
3. Click **Publish…**, read the change and click **Publish**.
4. Check the result of every relay. A relay that did not get the new roster still lets the
   technician in: publish again when it answers.

If you ever restore a relay from a backup, open **Team** again afterwards: the backup can still hold
the old roster. If the technician is listed again, remove them first. Then click **Publish…**, also
when only the line "has a different roster" is shown.

## 2. Attended computers: allow Accept only

On computers where somebody is in front of the screen, that person should click Accept for every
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

## 4. Also check

- **Tether Manage:** did the technician have the key backup and its passphrase, or a PC with Tether
  Manage? Then they can still sign policies and updates. Changing the passphrase does not help
  against a copy: you need new keys, see [Keys](management.md#keys).
- **Computers and Windows accounts:** take back the technician's PC and change the Windows, admin and
  VPN passwords they knew. This is outside Tether.
- **Custom apps:** a private download link works until it expires. **Custom apps** → **Revoke** ends
  it at once; apps already downloaded keep working.
- **Session list:** look at **Sessions** in Tether Manage for connections after the last working day.
