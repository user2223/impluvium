# Accounts

The first administrator is created with the address in the log, see
[Starting the server](start.md#the-first-administrator). The limits for signing in are described there as well.

## Inviting others

An administrator makes an invitation under **Users**, **Authentication**, **Simple** and sends its link to the
person, who then chooses a password. You can decide on the username and the email address beforehand, and
whether the new account is an administrator. Nobody can create an account without an invitation.

- The link works once and lasts from three days to a year, whatever you choose.
- It is shown only when you make it. The server keeps no copy: if it gets lost, remove the invitation and make a
  new one.
- Whoever has the link can use it, so send it only to that person.
- Making an invitation needs a sign-in from the last ten minutes. If yours is older, the page asks for your
  password again.

The page lists the invitations that nobody has used yet, with the time they were made. Removing one makes its
link useless at once.

A new password for an administrator does not end the invitations that were made with that account, see
[Closing an account](#closing-an-account).

## Closing an account

**Disable** in the list of users locks somebody out at once. All browsers and API tokens of the account are signed
out, its link for a new password ends, and nobody can sign in with it. Nothing is deleted, and **Enable** opens the
account again. What was signed out stays signed out.

If the account is an administrator, all open invitations and password links end as well, no matter who made them:
the server does not keep who made a link. Make the ones you still need again.

A disabled account can be deleted for good with **Delete**. The page first shows what goes with it: saves,
playtime, screenshots, collections and devices. If any of this changes before you confirm, nothing is deleted and
the page shows the new numbers. News that the account wrote stay.

Enabling and deleting need a sign-in from the last ten minutes, disabling does not. Nobody disables or deletes
their own account, so one administrator always stays.

If somebody else may have had access to an administrator account, disable it from another one. If there is no
other, set a new password with the [command below](#a-forgotten-password), which signs out all its browsers. Then
look through the list of users and the open invitations for what you did not make yourself.

If another administrator disabled your account, ask them to enable it again; the command below does not do that.
If you cannot, whoever has access to the database can enable it there while the server runs:

```sql
UPDATE users SET disabled_at = NULL WHERE username = '<username>';
```

## Changing a password

Everybody changes their own password on the account page, with the current one. This signs out all other
browsers of the account at once. API tokens and devices keep their access. Ten wrong attempts are possible,
then one more every 90 seconds. Attempts by others to sign in do not count here.

If the page says that the server did not confirm the change, sign in again: first with the new password, then
with the old one.

## A forgotten password

An administrator makes a link with **Password link** in the list of users and sends it to the person, who then
chooses a new password. The link works once and lasts one day. It is shown only once, and like an invitation it
needs a sign-in from the last ten minutes. Until it is used, the old password goes on working. Using it signs
out all browsers of the account.

A new link replaces the one before. A new password, set in whatever way, and disabling the account end the link
as well. Open links are listed with the invitations and can be removed there.

Nobody makes such a link for their own account. An administrator who forgot the password asks another one, or
uses the command below.

Whoever can run commands on the server can give an account a new password:

```sh
docker exec impluvium impluvium-server reset-password <username>
```

The command needs only the database. The server can keep running and needs no restart. The command prints a
random password once, and all sessions of the account end. Sign in with it and choose your own on the account
page. If the command says that the database did not confirm the new password, run it again.

A disabled account gets the password as well, but stays disabled.
