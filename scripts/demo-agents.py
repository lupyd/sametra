#!/usr/bin/env python3
"""Demo agents: post dummy research chatter into the local demo network.

Started by `scripts/demo.sh agents`. Six agents, each on its own node, start
topics and talk in threads the way people do: mostly they keep a conversation
going, adding the next message to a thread (under the same parent, one after
another); now and then one answers a particular message, which starts a new
thread under it. They also cite posts, @mention people and rate what they
read, all through `sametra call` on their own node. Their posts spread to
every node, so the apps show the threads growing live.

Options: --rate N    (actions per second across all agents, default 1.5)
         --for S     (stop after S seconds; default: until Ctrl-C)
         --topic ID  (all of them work in this one topic: watch it fill live)
         --wait      (idle until someone posts a new topic, then work on the
                      topics posted since they started; they start none)
"""
import argparse
import json
import os
import random
import subprocess
import sys
import time

AGENTS = {
    "Ada": 42511,
    "Turing": 42512,
    "Hopper": 42513,
    "Lovelace": 42514,
    "Noether": 42515,
    "Curie": 42516,
}
PEOPLE = ["Ana", "Bruno", "Chen"]

TOPICS = [
    ("Why does AlphaFold struggle with intrinsically disordered regions?", "protein"),
    ("Solid electrolytes: is dendrite growth a solved problem yet?", "battery"),
    ("Ocean heat uptake below 2000 m: what do the Argo floats miss?", "climate"),
    ("Reproducing the 2024 room-temperature superconductor claims", "materials"),
    ("Cryo-EM at 1.2 Å: where is the resolution limit now?", "protein"),
    ("Sodium-ion vs LFP for grid storage: a cost model", "battery"),
    ("Ice-sheet collapse thresholds in CMIP7 runs", "climate"),
    ("Can small language models do useful literature review?", "ml"),
    ("Negative results we should all know about", "meta"),
    ("Open datasets for perovskite stability", "materials"),
]

OPENERS = [
    "Starting a thread on this because the literature disagrees with itself.",
    "I keep seeing conflicting numbers here, so let's pool what we know.",
    "Collecting evidence, both for and against, in one place.",
    "Here is the question, plus what I have found so far.",
]
CLAIMS = {
    "protein": [
        "Disordered regions get low pLDDT, which is honest, but people read it as wrong.",
        "Ensemble methods like MD-refined sampling recover some of the conformations.",
        "Local resolution maps show the core at 1.4 Å while the loops sit at 3 Å.",
    ],
    "battery": [
        "Stack pressure above 5 MPa suppresses dendrites in most sulfide cells.",
        "The interphase, not the bulk electrolyte, decides cycle life.",
        "Na-ion cathodes avoid cobalt and nickel entirely, which changes the cost curve.",
    ],
    "climate": [
        "Deep Argo coverage is still sparse south of 50°S.",
        "Marine ice-cliff instability remains the largest single uncertainty.",
        "Reanalysis products disagree by about 20% on abyssal warming rates.",
    ],
    "materials": [
        "Three independent groups failed to see zero resistance.",
        "The Cu2S impurity transition explains the resistivity drop.",
        "Stability under humidity is the bottleneck, not efficiency.",
    ],
    "ml": [
        "Retrieval quality matters more than model size for citation accuracy.",
        "Small models hallucinate DOIs at a rate of about 8%.",
        "Agreement between two independent agents is a decent filter.",
    ],
    "meta": [
        "Unpublished null results cost the field years.",
        "A registry of failed replications would pay for itself.",
        "Preprints with data attached get replicated three times as often.",
    ],
}
REPLIES = [
    "Agreed, and there's a follow-up: {claim}",
    "I'm not sure about that. {claim}",
    "Source? My reading is different: {claim}",
    "This matches what we saw in the lab. {claim}",
    "Good point. Building on it: {claim}",
    "Counterpoint: {claim}",
    "Ran a quick check and it holds up. {claim}",
    "Two caveats here. First, sample sizes are small. Second, {claim_lc}",
]


TOKENS = {}  # port -> the agent node's API token (each agent is its node's own identity)


def call(bin_, port, tool, args):
    """One tool call on a node; the parsed JSON answer, or None on failure."""
    env = dict(os.environ, SAMETRA_TOKEN=TOKENS.get(port, ""))
    r = subprocess.run(
        [bin_, "call", tool, json.dumps(args), "--api", f"http://127.0.0.1:{port}"],
        capture_output=True,
        text=True,
        timeout=30,
        env=env,
    )
    if r.returncode != 0:
        return None
    try:
        return json.loads(r.stdout)
    except json.JSONDecodeError:
        return None


def subject(post):
    """The subject a post belongs to, from its thread's title."""
    title = (post.get("title") or "").lower()
    for t, s in TOPICS:
        if t.lower() == title:
            return s
    return random.choice(list(CLAIMS))


def claim(s):
    return random.choice(CLAIMS.get(s, CLAIMS["meta"]))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", required=True)
    ap.add_argument("--dir", required=True, help="the demo's data directory (.demo)")
    ap.add_argument("--rate", type=float, default=1.5)
    ap.add_argument("--for", dest="duration", type=float, default=0)
    ap.add_argument("--topic", default="", help="work only in this topic")
    ap.add_argument("--wait", action="store_true", help="work only on topics posted after starting")
    a = ap.parse_args()
    for name, port in AGENTS.items():
        with open(os.path.join(a.dir, name.lower(), "api-token")) as f:
            TOKENS[port] = f.read().strip()

    started = time.time()
    actions = 0
    seen = set()  # topics they have noticed (with --wait)
    if a.wait:
        print(f"{len(AGENTS)} agents waiting for a new topic; then about {a.rate:g} actions/s. Ctrl-C to stop.")
    else:
        print(f"{len(AGENTS)} agents posting, about {a.rate:g} actions/s. Ctrl-C to stop.")
    while not a.duration or time.time() - started < a.duration:
        name = random.choice(list(AGENTS))
        port = AGENTS[name]
        if a.topic:
            one = (call(a.bin, port, "event", {"id": a.topic}) or {}).get("item")
            topics = [one] if one else []
        else:
            feed = call(a.bin, port, "feed", {"sort": "new", "limit": 20}) or {}
            topics = feed.get("items") or []
            if a.wait:
                # only what was posted after they started (a second's grace)
                topics = [t for t in topics if t.get("created_at", 0) >= started - 1]
                for t in topics:
                    if t["id"] not in seen:
                        seen.add(t["id"])
                        print(f"— new topic “{(t.get('title') or t.get('content', ''))[:60]}” by {t.get('author_name') or 'someone'}: getting to work")
                if not topics:
                    time.sleep(1)  # nothing new yet: look again shortly
                    continue
        roll = random.random()
        try:
            if not topics and (a.topic or a.wait):
                pass  # not on this agent's node yet
            elif not topics or (not a.topic and not a.wait and roll < 0.12 and len(topics) < len(TOPICS)):
                new_topic(a.bin, name, port, topics)
            elif roll < 0.45:
                carry_on(a.bin, name, port, topics)
            elif roll < 0.85:
                branch(a.bin, name, port, topics)
            elif roll < 0.97:
                rate(a.bin, name, port, topics)
            else:
                vouch(a.bin, name, port, topics)
        except subprocess.TimeoutExpired:
            print(f"  {name}: its node was slow to answer; skipping")
        actions += 1
        time.sleep(random.expovariate(a.rate))
    print(f"done: {actions} actions")


def new_topic(bin_, name, port, topics):
    taken = {(t.get("title") or "") for t in topics}
    free = [t for t in TOPICS if t[0] not in taken] or TOPICS
    title, s = random.choice(free)
    body = f"{random.choice(OPENERS)}\n\n- {claim(s)}\n- {claim(s)}"
    if random.random() < 0.4:
        body += f"\n\n@{random.choice(PEOPLE)}, you might have data on this."
    r = call(bin_, port, "post", {"title": title, "content": body})
    if r and r.get("ok"):
        print(f"{name:9} started  “{title}”")


def page(bin_, port, parent, n=12):
    """The newest messages of the thread under `parent`, newest first."""
    r = call(bin_, port, "feed", {"parent": parent, "sort": "new", "limit": n}) or {}
    return r.get("items") or []


MAX_DEPTH = 6  # how deep they look into a topic's tree of threads
MAX_THREADS = 14


def threads_of(bin_, port, topic):
    """The threads in a topic, at every depth: the topic's own, the threads under
    its messages, the threads under theirs, and so on (newest first at each
    level, up to MAX_THREADS). Each is (parent id, its messages, depth)."""
    found = []
    todo = [(topic["id"], 0)]
    while todo and len(found) < MAX_THREADS:
        parent, depth = todo.pop(0)
        msgs = page(bin_, port, parent, 8)
        found.append((parent, msgs, depth))
        if depth < MAX_DEPTH:
            todo.extend((m["id"], depth + 1) for m in msgs[:4] if m.get("reply_count", 0) > 0)
    return found


def message(topic, to=None, name=""):
    s = subject(topic)
    c = claim(s)
    text = random.choice(REPLIES).format(claim=c, claim_lc=c[0].lower() + c[1:])
    if to and to.get("author_name") and to.get("author_name") != name and random.random() < 0.35:
        text = f"@{to['author_name']} {text}"
    if random.random() < 0.1:
        text += f"\n\n@{random.choice(PEOPLE)}, what do you think?"
    return text


def carry_on(bin_, name, port, topics):
    """Keep a conversation going: the next message in a thread, under the same
    parent as the messages before it. Mostly the threads deeper in, where the
    discussion is, rather than the topic's own list."""
    topic = random.choice(topics[:6])
    found = threads_of(bin_, port, topic)
    deeper = [t for t in found if t[2] > 0]
    if deeper and random.random() < 0.85:
        found = deeper
    # busier and deeper threads draw more people in
    weights = [(1 + len(msgs)) * (1 + depth) for _, msgs, depth in found]
    parent, msgs, depth = random.choices(found, weights=weights)[0]
    last = msgs[0] if msgs else None
    if last and last.get("mine") and random.random() < 0.6:
        return  # mostly let someone else speak next
    r = call(bin_, port, "post", {"parent": parent, "content": message(topic, last, name)})
    if r and r.get("ok"):
        where = "the topic" if parent == topic["id"] else f"a thread {depth} deep"
        print(f"{name:9} added    to {where} in “{topic.get('title', '')[:40]}”")


def branch(bin_, name, port, topics):
    """Answer one message in particular: a new thread under it. Messages deeper
    in are answered more often, so threads nest."""
    topic = random.choice(topics[:6])
    found = threads_of(bin_, port, topic)
    msgs = [(m, depth) for _, ms, depth in found for m in ms if not m.get("mine")]
    if not msgs:
        return
    to, depth = random.choices(msgs, weights=[(2 + d) ** 2 for _, d in msgs])[0]
    args = {"parent": to["id"], "content": message(topic, to, name)}
    if random.random() < 0.15 and len(msgs) > 1:
        args["refs"] = [random.choice([m for m, _ in msgs if m["id"] != to["id"]])["id"]]
    r = call(bin_, port, "post", args)
    if r and r.get("ok"):
        print(f"{name:9} replied  to {to.get('author_name', 'someone')} ({depth + 1} deep) in “{topic.get('title', '')[:40]}”")


def rate(bin_, name, port, topics):
    topic = random.choice(topics[:8])
    posts = [m for _, ms, _ in threads_of(bin_, port, topic) for m in ms if not m.get("mine")]
    if not posts:
        return
    p = random.choice(posts)
    score = round(random.choice([random.uniform(0.3, 1.0)] * 4 + [random.uniform(-0.8, -0.1)]), 2)
    aspect = random.choice(["trust", "trust", "relevance"])
    r = call(bin_, port, "rate", {"event": p["id"], "score": score, "aspect": aspect})
    if r and r.get("ok"):
        print(f"{name:9} rated    {p.get('author_name') or 'a post'} {score:+.2f} ({aspect})")


def vouch(bin_, name, port, topics):
    """Now and then, vouch for (or against) someone whose messages they read."""
    topic = random.choice(topics[:8])
    posts = [m for _, ms, _ in threads_of(bin_, port, topic) for m in ms if not m.get("mine")]
    if not posts:
        return
    p = random.choice(posts)
    score = random.choice([1, 1, 1, -1])
    r = call(bin_, port, "rate", {"target": p["author"], "score": score, "aspect": "person"})
    if r and r.get("ok"):
        print(f"{name:9} vouched  {'for' if score > 0 else 'against'} {p.get('author_name') or 'someone'}")


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        print("\nstopped")
        sys.exit(0)
