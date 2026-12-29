# Remote Desktop to the test VM with several monitors, without a window anywhere (vm-two-monitors-e2e.mjs). Runs in WSL:
# FreeRDP on a virtual X server that is told of as many monitors as wanted; Windows makes real ones of them, with their
# own sizes and places.
#   python3 rdp-monitors.py <ip> <user> [more options of xfreerdp]
# Input: the password, then a line for every arrangement, the main monitor first: "1280x800+0+0 1024x768-1024+200".
# Env: FREERDP, the folder with freerdp2-x11 and its libraries unpacked (default ~/t071-rdp/root); needs Xvfb and xrandr.
import ctypes, os, re, signal, socket, subprocess, sys, threading, time

ip, user = sys.argv[1:3]
root = os.path.expanduser(os.environ.get("FREERDP", "~/t071-rdp/root"))
PIPE = 'const s=require("net").connect(3389,process.argv[1]);s.setNoDelay(true);process.stdin.pipe(s);s.pipe(process.stdout);for(const e of["close","error"])s.on(e,()=>process.exit())'

def serve(c):
    """WSL does not reach the Hyper-V network: every connection goes through a node of Windows."""
    p = subprocess.Popen(["/mnt/c/Program Files/nodejs/node.exe", "-e", PIPE, ip], stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0)
    def up():
        try:
            while d := c.recv(65536): p.stdin.write(d)
        except OSError: pass
        p.kill()
    threading.Thread(target=up, daemon=True).start()
    try:
        while d := p.stdout.read(65536): c.sendall(d)
    except OSError: pass
    c.close()

srv = socket.create_server(("127.0.0.1", 0))
def bridge():
    while True: threading.Thread(target=serve, args=(srv.accept()[0],), daemon=True).start()
threading.Thread(target=bridge, daemon=True).start()

env = {**os.environ, "DISPLAY": f":{os.getpid()}"} # not -displayfd: it wants a socket in /tmp, which WSL keeps for itself
# -noreset: it would forget the monitors with every client that leaves. prctl: it ends with this script, however that
# ends, and takes its lock file along, which it does not do when it is killed.
x = subprocess.Popen(["Xvfb", env["DISPLAY"], "-screen", "0", "3840x2160x24", "-noreset"], stderr=subprocess.DEVNULL, preexec_fn=lambda: ctypes.CDLL(None).prctl(1, signal.SIGTERM))
for _ in range(50):
    time.sleep(0.2)
    if not subprocess.run(["xrandr"], env=env, capture_output=True).returncode: break
subprocess.run(["xrandr", "--output", "screen", "--off", "--fb", "3800x2160"], env=env, check=True) # it would hold the size
password, rdp, known, width = sys.stdin.readline().strip(), None, [], 3800

def arrange(line):
    global known, width
    m = [tuple(map(int, re.fullmatch(r"(\d+)x(\d+)([+-]\d+)([+-]\d+)", g).groups())) for g in line.split()]
    left, top = min(g[2] for g in m), min(g[3] for g in m) # X knows no negative places; FreeRDP counts from the main one
    for n in known: subprocess.run(["xrandr", "--delmonitor", n], env=env, check=True)
    known = [f"m{i}" for i in range(len(m))]
    for i, (n, (wd, h, a, b)) in enumerate(zip(known, m)):
        subprocess.run(["xrandr", "--setmonitor", n if i else "*" + n, f"{wd}/{wd // 4}x{h}/{h // 4}+{a - left}+{b - top}", "none" if i else "screen"], env=env, check=True, stdout=subprocess.DEVNULL)
    # A changed screen size is what FreeRDP looks at its monitors for.
    width = 7640 - width
    subprocess.run(["xrandr", "--fb", f"{width}x2160"], env=env, check=True)

try:
    for line in sys.stdin:
        arrange(line)
        if not rdp:
            rdp = subprocess.Popen([f"{root}/usr/bin/xfreerdp", f"/v:127.0.0.1:{srv.getsockname()[1]}", f"/u:{user}", "/d:.", "/from-stdin:force", "/cert:ignore", "/multimon", "/f", "/dynamic-resolution", "/log-level:WARN", *sys.argv[3:]],
                env={**env, "LD_LIBRARY_PATH": f"{root}/usr/lib/x86_64-linux-gnu"}, stdin=subprocess.PIPE, stdout=sys.stderr, text=True)
            rdp.stdin.write(password + "\n"); rdp.stdin.flush()
        print("arranged", line.strip(), flush=True)
finally:
    if rdp: rdp.kill()
