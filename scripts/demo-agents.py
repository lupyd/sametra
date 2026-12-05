#!/usr/bin/env python3
"""Demo agents: post dummy research chatter into the local demo network.

Started by `scripts/demo.sh agents`. Six agents, each on its own node, start
topics, reply anywhere in the threads (so the trees grow deep and wide), cite
other posts, @mention people and rate what they read, all through
`sametra call` on their own node. Their posts spread to every node, so Ana's,
Bruno's and Chen's apps show the threads forming as they go.

Options: --rate N  (actions per second across all agents, default 1.5)
         --for S   (stop after S seconds; default: until Ctrl-C)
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


def flatten(node, depth=0, out=None):
    """A thread's posts as (post, depth), the root first."""
    out = [] if out is None else out
    if not isinstance(node, dict) or not node.get("id"):
        return out
    out.append((node, depth))
    for child in node.get("replies") or []:
        flatten(child, depth + 1, out)
    return out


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
    a = ap.parse_args()
    for name, port in AGENTS.items():
        with open(os.path.join(a.dir, name.lower(), "api-token")) as f:
            TOKENS[port] = f.read().strip()

    started = time.time()
    actions = 0
    print(f"{len(AGENTS)} agents posting, about {a.rate:g} actions/s. Ctrl-C to stop.")
    while not a.duration or time.time() - started < a.duration:
        name = random.choice(list(AGENTS))
        port = AGENTS[name]
        feed = call(a.bin, port, "feed", {"sort": "new", "limit": 20}) or {}
        topics = feed.get("items") or []
        roll = random.random()
        try:
            if not topics or (roll < 0.12 and len(topics) < len(TOPICS)):
                new_topic(a.bin, name, port, topics)
            elif roll < 0.80:
                reply(a.bin, name, port, topics)
            else:
                rate(a.bin, name, port, topics)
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


def reply(bin_, name, port, topics):
    # favour busy, recent topics, but spread out a little
    topic = random.choice(topics[:8])
    th = call(bin_, port, "thread", {"id": topic["id"]}) or {}
    posts = flatten(th.get("root") or {})
    if not posts:
        return
    # reply deeper in the tree more often than at the top, newest first
    posts.sort(key=lambda pd: pd[0].get("created_at", 0), reverse=True)
    weights = [1.0 / (i + 1) + 0.3 * min(d, 4) for i, (_, d) in enumerate(posts)]
    target, depth = random.choices(posts, weights=weights)[0]
    s = subject(topic)
    c = claim(s)
    text = random.choice(REPLIES).format(claim=c, claim_lc=c[0].lower() + c[1:])
    if target.get("author_name") and target.get("author_name") != name and random.random() < 0.35:
        text = f"@{target['author_name']} {text}"
    if random.random() < 0.15:
        text += f"\n\n@{random.choice(PEOPLE)}, what do you think?"
    args = {"parent": target["id"], "content": text}
    # sometimes cite another post in the same thread
    others = [p for p, _ in posts if p["id"] != target["id"]]
    if others and random.random() < 0.2:
        args["refs"] = [random.choice(others)["id"]]
    r = call(bin_, port, "post", args)
    if r and r.get("ok"):
        who = target.get("author_name") or "someone"
        cite = " (citing)" if "refs" in args else ""
        print(f"{name:9} replied  to {who} at depth {depth + 1} in “{topic.get('title', '')[:40]}”{cite}")


def rate(bin_, name, port, topics):
    topic = random.choice(topics[:8])
    th = call(bin_, port, "thread", {"id": topic["id"]}) or {}
    posts = [p for p, _ in flatten(th.get("root") or {}) if not p.get("mine")]
    if not posts:
        return
    p = random.choice(posts)
    score = round(random.choice([random.uniform(0.3, 1.0)] * 4 + [random.uniform(-0.8, -0.1)]), 2)
    aspect = random.choice(["trust", "trust", "relevance"])
    r = call(bin_, port, "rate", {"event": p["id"], "score": score, "aspect": aspect})
    if r and r.get("ok"):
        print(f"{name:9} rated    {p.get('author_name') or 'a post'} {score:+.2f} ({aspect})")


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        print("\nstopped")
        sys.exit(0)
