# The game library

The server finds games in folders, called sources. An administrator enters them under **Administration →
Library**. The server only reads there: it never writes, moves or deletes a file of the library.

## How the folders are laid out

Every folder directly in a source is one game, and its name is the name that the server suggests for the game:

```text
/library
├── Half-Life
├── Portal
└── The_Longest_Journey
```

The server does not look any deeper to find games. It skips files (archives such as `.zip` too), links, folders
whose name starts with a dot and names that are not valid UTF-8, and says how many entries it skipped. Folders
that systems and storage devices create by themselves, such as `lost+found` and `@eaDir`, do not count.

## Where a source can be

A source is the library directory (`IMPLUVIUM_LIBRARY_DIR`, `/library` in the [server image](image.md)) or a
folder in it. Nothing else can be entered. The library directory itself may be a link, but no link in it is
followed.

Games on several disks are mounted side by side, and each becomes a source of its own:

```sh
--mount type=bind,source=/mnt/disk1/games,target=/library/disk1,readonly \
--mount type=bind,source=/mnt/nas/games,target=/library/nas,readonly
```

A source may also lie in another one, such as `/library` and `/library/nas`. The outer source leaves out the
folder that is a source itself or has one in it.

## Read access

The server runs as UID and GID `10001` in the server image. This user needs the read (`r`) and the search (`x`)
permission on the folder of the source, and the search permission on every folder above it. To check that on the
host:

```sh
sudo setpriv --reuid=10001 --regid=10001 --clear-groups ls /srv/impluvium/library
```

If the games belong to somebody else and should stay so, an access control list gives the server the right to read
them:

```sh
sudo setfacl -R -m u:10001:rX -m d:u:10001:rX /srv/impluvium/library
```

## Adding games

**Add games** lists the folders of each source that are no games yet. Choose folders, correct the names if needed and
add them all at once. The server suggests the name of the folder, with spaces instead of underscores. Nothing else
is guessed, so remove a version number or the name of a release group yourself.

**Select all** leaves out names that exist twice and games that were removed before. A folder that is no game after
all can be removed again. It then stays in the list, marked as removed, and comes back with its old name when it is
added again.

A renamed folder appears as a new one, and its game as missing. Give the folder its old name again to keep the game.

**Library** then lists all games. **Remove** hides a game and touches no file. Add its folder again to bring it back
with everything that belongs to it.

## Describing a game

The name of a game under **Library** opens its page. There an administrator corrects the name and enters a short
description, the day of the release and a longer description in Markdown. HTML in it is shown as text, and a link that
would run a script leads nowhere.

A game has a cover for the store, a background for the top of its page, and up to 20 more pictures in an order of
your choice. JPEG, PNG and WebP work. The browser makes a large picture smaller before it sends it: a cover to at most
600 × 900 pixels, the others to 1920 × 1080. A picture of the server is seen by everybody who may see one of its games.
What no game uses any more goes with the nightly cleanup, once its upload was more than seven days ago.

**Recommend in the store** puts a game into the row at the top of the store. It shows the twelve recommended games that
were added last.

Everything is saved at once or not at all. Two administrators who change different fields of one game do not
overwrite each other. In the same field the later one counts.

## What the page says about a source

| State | Meaning and remedy |
|---|---|
| New folders | The folder was read. The number counts the folders that are no games yet. |
| The folder of a game is missing | The source was read, but this folder is not in it. The game stays as it is. A renamed folder shows up as a new one. |
| No folders, although games belong here | This is what a disk looks like that is not mounted. Mount it and check again. |
| The folder does not exist | Its mount or the folder is missing. |
| The server may not read the folder | See [Read access](#read-access). A disk with errors gives the same answer. |
| The drive does not answer | The server waits 30 seconds, long enough for a sleeping disk. Nothing else is blocked meanwhile. |
| Not in the library directory | The setting `IMPLUVIUM_LIBRARY_DIR` was changed, or a link leads to the folder. |

None of these states changes a game. When the disk is back, everything is as before.

### Disks that are mounted later

A container sees only what was mounted when it started. If a disk is mounted on the host afterwards, for example
a network drive or a USB disk, restart the container, or let it follow the mounts of the host:

```sh
--mount type=bind,source=/srv/impluvium/library,target=/library,readonly,bind-propagation=rslave
```

## Moving, removing and bringing back

**Change** gives a source another name or another folder. Enter the new folder after the games have moved: they
stay the same games and are looked for there under the names of their folders.

**Remove** hides a source and its games everywhere. Nothing is deleted. Enter the same folder again, and the
source is back with its games, even while the disk is away. Only a source that never had a game is deleted for
good.

A folder can belong to one source only. If a removed source has the folder that another source should move to, the
page names it. A folder that is a game, or lies in one, cannot be a source.
