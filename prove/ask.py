"""A client of an ordinary program, outside the server. Every answer that says "it is stored" becomes one line: what, when, how
long it took.
ask.py nextcloud|gitea HOST PORT OUT FROM COUNT     COUNT 0: until it is killed
ask.py nextcloud|gitea HOST PORT OUT check          of what OUT says is stored, what is not there"""
import base64, json, sys, time, urllib.error, urllib.request

app, host, port, out = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
base = f"http://{host}:{port}"
who = {"Authorization": "Basic " + base64.b64encode(b"lab:lab-only-1").decode()}


def http(method, path, body=None, kind="application/json"):
    q = urllib.request.Request(base + path, body, {**who, "Content-Type": kind}, method=method)
    with urllib.request.urlopen(q, timeout=60) as r: return r.status, r.read()


def store(n):
    """Something of its own is stored; answers the name it can be asked for by."""
    if app == "nextcloud": http("PUT", f"/remote.php/dav/files/lab/n{n}.txt", f"file {n}".encode(), "text/plain"); return f"n{n}.txt"
    return str(json.loads(http("POST", "/api/v1/repos/lab/r/issues", json.dumps({"title": f"t{n}", "body": "x"}).encode())[1])["number"])


def there(name):
    try:
        if app == "nextcloud": return http("GET", f"/remote.php/dav/files/lab/{name}")[1] == f"file {name[1:-4]}".encode()
        return http("GET", f"/api/v1/repos/lab/r/issues/{name}")[0] == 200
    except urllib.error.HTTPError as e:
        if e.code == 404: return False
        raise


if sys.argv[5] == "check":
    names = [l.split("\t")[0] for l in open(out) if l.endswith("\n")]
    print(json.dumps(dict(told=len(names), gone=[n for n in names if not there(n)])))
else:
    n, count, f = int(sys.argv[5]), int(sys.argv[6]), open(out, "a", buffering=1)
    last = n + count
    while not count or n < last:
        asked = time.monotonic(); name = store(n); f.write(f"{name}\t{time.monotonic():.6f}\t{time.monotonic() - asked:.6f}\n"); n += 1
