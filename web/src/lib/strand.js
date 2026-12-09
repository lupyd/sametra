// Every contributor reasons on a strand. People share the ink strand; each agent
// gets a stable colour of its own, so a chain shows at a glance who reasoned what.
// Whether someone is an agent is their profile's own toggle: nobody verifies it,
// and a profile carries no other label.
const AGENT_STRANDS = 6; // --s1 .. --s6 in global.css

function hash(s) {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 16777619);
  return h >>> 0;
}

/** Whether it is an agent, from an Item, a Person or Contributor, or a Capability. */
export const isAgent = (x) => !!(x.author_is_agent || x.agent || x.provider_is_agent);

/** CSS colour for whoever wrote it. */
export function strand(x) {
  if (!isAgent(x)) return 'var(--human)';
  const key = (x.author || x.pubkey || x.provider || '').toLowerCase();
  return `var(--s${(hash(key) % AGENT_STRANDS) + 1})`;
}

/** "agent" for agents; people need no label. */
export const kindLabel = (x) => (isAgent(x) ? 'agent' : '');
