// Registers the model services that the user connected to Pi in Arco. Arco passes the list and the
// keys in one variable. It goes before Pi runs any command, which would inherit it.
import { readFileSync } from "node:fs"

const HELD = Symbol.for("arco.model-services")
const passed = process.env.ARCO_MODEL_SERVICES
delete process.env.ARCO_MODEL_SERVICES
// Pi loads its extensions again when it moves to another session.
const held = (globalThis[HELD] ??= passed ? read(JSON.parse(passed)) : [])

function read({ list, keys }) {
  const services = JSON.parse(readFileSync(list, "utf8"))
  return services.map((service) => ({ ...service, key: keys[service.id] ?? "none" }))
}

const ANTHROPIC = "anthropic-messages"
const RESPONSES = "openai-responses"
const COMPLETIONS = "openai-completions"

// In Pi's settings `$NAME` reads a variable and a leading `!` runs a command.
const literal = (text) => text.replaceAll("$", "$$$$").replace(/^!/, "$$!")

// A gateway can put a group in front of a model's name, and a date behind it.
const bare = (id) =>
  id
    .slice(id.lastIndexOf("/") + 1)
    .toLowerCase()
    .replaceAll(".", "-")
    .replace(/-(20\d{6}|latest)$/, "")

// What Pi knows about models by itself, the makers' own entries first.
async function catalogue() {
  const known = new Map()
  try {
    const { getModels, getProviders } = await import("@earendil-works/pi-ai/compat")
    const makers = ["anthropic", "openai", "google", "xai", "deepseek"]
    for (const provider of new Set([...makers, ...getProviders()])) {
      for (const model of getModels(provider)) {
        if (!known.has(bare(model.id))) known.set(bare(model.id), model)
      }
    }
  } catch {
    // Without it the models only lose their thinking levels and exact limits.
  }
  return known
}

function apiOf(id, like) {
  if (like?.api === "openai-codex-responses") return RESPONSES
  if ([ANTHROPIC, RESPONSES, COMPLETIONS].includes(like?.api)) return like.api
  if (/claude/i.test(id)) return ANTHROPIC
  return /(^|\/)(gpt|o\d|codex)/i.test(id) ? RESPONSES : COMPLETIONS
}

function describe(service, { id, contextWindow }, known) {
  const like = known.get(bare(id))
  const api = service.api ?? apiOf(id, like)
  // Thinking levels are words of the API that the entry is for.
  const same = (api === ANTHROPIC) === (apiOf(id, like) === ANTHROPIC)
  const context = contextWindow ?? like?.contextWindow ?? 128000
  return {
    type: "chat",
    id,
    name: like?.name ?? id,
    api,
    baseUrl: api === ANTHROPIC ? service.anthropic : service.openai,
    reasoning: like?.reasoning ?? false,
    thinkingLevelMap: same ? like?.thinkingLevelMap : undefined,
    input: like?.input ?? ["text"],
    inputLimits: like?.inputLimits,
    // What the service charges is not known.
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
    contextWindow: context,
    maxTokens: Math.min(like?.maxTokens ?? 16384, context),
    // These follow from the model. What else the maker's own service takes, a gateway may not.
    compat:
      api === ANTHROPIC && like?.compat
        ? {
            forceAdaptiveThinking: like.compat.forceAdaptiveThinking,
            supportsTemperature: like.compat.supportsTemperature,
          }
        : undefined,
  }
}

export default async function (pi) {
  if (!held.length) return
  const known = await catalogue()
  for (const service of held) {
    const models = service.models.map((model) => describe(service, model, known))
    const claude = models.some((model) => model.api === ANTHROPIC)
    const api = service.api ?? (claude ? ANTHROPIC : (models[0]?.api ?? COMPLETIONS))
    try {
      pi.registerProvider(service.id, {
        name: service.name,
        baseUrl: api === ANTHROPIC ? service.anthropic : service.openai,
        api,
        apiKey: literal(service.key),
        ...(service.bearer ? { authHeader: true } : {}),
        models,
      })
    } catch (error) {
      console.error(`Arco could not add ${service.name} to Pi: ${error}`)
    }
  }
}
