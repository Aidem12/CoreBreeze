// Named profiles ("Desktop", "Gaming"...): a performance profile plus fan settings,
// kept in localStorage.
import { Mode, PowerMode, TempSettings, clampRpm, clampStart, powerModes, TEMP_MIN, TEMP_MAX } from './modes'

export interface Profile {
    id: string
    name: string
    /** HP performance profile; null leaves the current one as it is. */
    power: PowerMode | null
    /** Games at 60 FPS and the screen at 60 Hz. */
    limited: boolean
    /** The CPU may use its turbo; off unless the user turned it on. */
    turbo: boolean
    fan: Mode
    manual: { cpuRpm: number, gpuRpm: number }
    temp: TempSettings
}

const KEY = 'profiles'
/** The built-in profile: always there, first, and saves every change by itself. */
export const DEFAULT_PROFILE_ID = 'default'
export const DEFAULT_PROFILE_NAME = 'Default'
const ACTIVE_KEY = 'activeProfile'
export const NAME_MAX = 24

function sanitize(raw: any): Profile | null {
    if (!raw || typeof raw.id !== 'string' || typeof raw.name !== 'string') return null
    const fan: Mode = ['auto', 'manual', 'temp', 'max'].includes(raw.fan) ? raw.fan : 'auto'
    const power: PowerMode | null = raw.power in powerModes ? raw.power : null
    const t = raw.temp ?? {}
    const maxTemp = Math.min(TEMP_MAX, Math.max(TEMP_MIN, Math.round(Number(t.maxTemp)) || 80))
    return {
        id: raw.id,
        name: raw.name.slice(0, NAME_MAX),
        power,
        limited: raw.limited === true,
        turbo: raw.turbo === true,
        fan,
        manual: { cpuRpm: clampRpm(Number(raw.manual?.cpuRpm)), gpuRpm: clampRpm(Number(raw.manual?.gpuRpm)) },
        temp: {
            startTemp: clampStart(t.startTemp, maxTemp),
            maxTemp,
            minRpm: clampRpm(Number(t.minRpm)),
            maxRpm: clampRpm(Number(t.maxRpm)),
            useGpuTemp: t.useGpuTemp !== false,
        },
    }
}

export function loadProfiles(): Profile[] {
    try {
        const list = JSON.parse(localStorage.getItem(KEY) ?? '[]')
        return Array.isArray(list) ? list.map(sanitize).filter((p): p is Profile => p !== null) : []
    } catch {
        return []
    }
}

export function saveProfiles(list: Profile[]) {
    localStorage.setItem(KEY, JSON.stringify(list))
}

export function newProfileId() {
    return `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`
}

export function getActiveProfileId() {
    return localStorage.getItem(ACTIVE_KEY)
}

export function setActiveProfileId(id: string | null) {
    if (id) localStorage.setItem(ACTIVE_KEY, id)
    else localStorage.removeItem(ACTIVE_KEY)
}

// ---------- Learned speeds ----------

/** Speeds the temperature mode found for the load a profile is used with;
 * null for a fan it has not learned yet. */
export interface LearnedSpeeds {
    cpuRpm: number | null
    gpuRpm: number | null
}

const LEARNED_KEY = 'learned'

function loadLearned(): Record<string, LearnedSpeeds & { range: string }> {
    try {
        return JSON.parse(localStorage.getItem(LEARNED_KEY) ?? '{}') ?? {}
    } catch {
        return {}
    }
}

/** A speed learned for another range does not apply. */
const rangeOf = (temp: TempSettings) => `${temp.startTemp}-${temp.maxTemp}`

export function getLearned(id: string, temp: TempSettings): LearnedSpeeds {
    const saved = loadLearned()[id]
    const speed = (rpm: unknown) => saved?.range === rangeOf(temp) && typeof rpm === 'number' ? clampRpm(rpm) : null
    return { cpuRpm: speed(saved?.cpuRpm), gpuRpm: speed(saved?.gpuRpm) }
}

/** Null forgets what the profile had learned. */
export function setLearned(id: string, temp: TempSettings, speeds: LearnedSpeeds | null) {
    const all = loadLearned()
    if (speeds) all[id] = { ...speeds, range: rangeOf(temp) }
    else delete all[id]
    localStorage.setItem(LEARNED_KEY, JSON.stringify(all))
}

/** One line describing what a profile does, for its tooltip. */
export function describeProfile(p: Profile) {
    const power = p.power ? powerModes[p.power] : 'current performance profile'
    const fan = {
        auto: 'BIOS fan curve',
        manual: `fans CPU ${p.manual.cpuRpm} / GPU ${p.manual.gpuRpm} RPM`,
        temp: `fans hold ${p.temp.startTemp}-${p.temp.maxTemp} °C (${p.temp.minRpm}-${p.temp.maxRpm} RPM)`,
        max: 'fans at full speed',
    }[p.fan]
    return `${power} · ${p.turbo ? 'turbo · ' : ''}${p.limited ? '60 Hz · ' : ''}${fan}`
}

export function isDefaultProfile(p: Profile | undefined | null) {
    return p?.id === DEFAULT_PROFILE_ID
}

/** Puts the Default profile first, creating it from `initial` if missing. */
export function withDefaultProfile(list: Profile[], initial: Omit<Profile, 'id' | 'name'>): Profile[] {
    const found = list.find(isDefaultProfile)
    const others = list.filter(p => !isDefaultProfile(p))
    const fallback: Profile = { ...initial, id: DEFAULT_PROFILE_ID, name: DEFAULT_PROFILE_NAME }
    return [found ? { ...found, name: DEFAULT_PROFILE_NAME } : fallback, ...others]
}
