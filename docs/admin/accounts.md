# Accounts

The first administrator is created with the address in the log, see
[Starting the server](start.md#the-first-administrator). The limits for signing in are described there as well.

## Changing a password

Everybody changes their own password on the account page, with the current one. This signs out all other
browsers of the account at once. API tokens and devices keep their access. Ten wrong attempts are possible,
then one more every 90 seconds. Attempts by others to sign in do not count here.

If the page says that the server did not confirm the change, sign in again: first with the new password, then
with the old one.

## A forgotten password

Whoever can run commands on the server can give an account a new password:

```sh
docker exec impluvium impluvium-server reset-password <username>
```

The command needs only the database. The server can keep running and needs no restart. The command prints a
random password once, and all sessions of the account end. Sign in with it and choose your own on the account
page. If the command says that the database did not confirm the new password, run it again.

A disabled account gets the password as well, but stays disabled.
