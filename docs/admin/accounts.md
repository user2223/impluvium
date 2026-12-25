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

If somebody else may have had access to an administrator account, look through the open invitations and the list
of users as well. A new password for that account does not end the invitations that were made with it.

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
