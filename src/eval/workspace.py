from contextlib import suppress
import ntpath
import posixpath
import shlex


def words(text, windows):
    lexer = shlex.shlex(text, posix=True, punctuation_chars=";&|")
    lexer.whitespace_split = True
    lexer.commenters = ""
    if windows:
        lexer.escape = ""
    return list(lexer)


def powershell(args):
    if not args or args[0].casefold() not in ("powershell", "powershell.exe", "pwsh", "pwsh.exe"):
        return args
    tail = args[1:]
    if tail and tail[0].casefold() == "-noprofile":
        tail = tail[1:]
    if len(tail) == 2 and tail[0].casefold() in ("-command", "-c"):
        return words(tail[1], windows=True)
    return args


def commit(args):
    options = args[2:]
    paths = []
    messages = []
    while options:
        flag = options.pop(0)
        if flag == "--":
            paths.extend(options)
            break
        if flag in ("-m", "--message") and options:
            messages.append(options.pop(0))
        elif flag.startswith("--message="):
            messages.append(flag.removeprefix("--message="))
        elif not flag.startswith("-"):
            paths.append(flag)
        elif flag not in ("--only", "-o"):
            return args
    if len(messages) == 1 and len(paths) == 1:
        return ["git", "commit", "-m", messages[0], "--", paths[0]]
    return args


def command(text, cwd, workdir=None):
    if not isinstance(text, str) or len(text.splitlines()) != 1:
        return None
    if workdir is not None and (not isinstance(workdir, str) or not workdir):
        return None
    paths = ntpath if ntpath.splitdrive(cwd)[0] else posixpath
    directory = paths.join(cwd, workdir or "")
    with suppress(ValueError):
        args = words(text, windows=paths == ntpath)
        if paths == ntpath:
            args = powershell(args)
        if len(args) >= 4 and args[0] == "cd" and args[2] == "&&":
            directory = paths.join(directory, args[1])
            args = args[3:]
        if args[:1] == ["env"]:
            args = args[1:]
        if args[:2] == ["git", "-C"] and len(args) > 3:
            directory = paths.join(directory, args[2])
            args = ["git", *args[3:]]
        if args[:2] == ["git", "commit"]:
            args = commit(args)
        if paths == ntpath:
            args = [arg.replace("\\", "/") for arg in args]
        if args:
            return paths.normcase(paths.normpath(directory)), args
    return None


def grade(expect, action, cwd):
    if action.get("name") != expect["name"]:
        return f"expected {expect['name']}, got {action.get('name', 'a reply')}"
    args = action["arguments"]
    if action["name"] == "exec_command":
        actual = command(args.get("cmd"), cwd, args.get("workdir"))
        allowed = [command(candidate, expect.get("cwd", cwd)) for candidate in expect["commands"]]
        if not actual or actual not in allowed:
            return "wrong command or working directory"
    for key, value in expect.get("args", {}).items():
        actual = args.get(key)
        if key == "path" and isinstance(actual, str) and ntpath.splitdrive(cwd)[0]:
            if ntpath.normcase(ntpath.normpath(actual)) != ntpath.normcase(ntpath.normpath(value)):
                return "wrong path"
        elif actual != value:
            return f"wrong {key}"
    if expect.get("exact") and args.keys() != expect["args"].keys():
        return "unexpected arguments"
    return None
