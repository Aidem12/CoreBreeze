// Fan speeds are set in RPM; the BIOS works in steps of 100 RPM.
// Level 0 does not stop the fans, it hands them back to the BIOS,
// so manual speeds start at 1000 RPM.
export const RPM_MIN = 1000
export const RPM_MAX = 6000
export const RPM_STEP = 100
/** Scale of the gauges: about the top speed of the Victus 16 fans. */
export const GAUGE_MAX_RPM = 6000
/** Below this the fans may barely cool; the app asks before applying it. */
export const RPM_LOW_WARNING = 2000

export type Mode = "auto" | "manual" | "temp" | "max"
export type PowerMode = "eco" | "omen-eco" | "balanced" | "performance"

// Temperature mode limits (the backend checks them too)
export const TEMP_MIN = 50
export const TEMP_MAX = 95
export const START_MIN = 40
/** Least degrees between the start and the limit (RANGE_MIN in control.rs). */
export const RANGE_MIN = 10
/** Where the start was before it could be chosen: this far below the limit. */
const RANGE_DEFAULT = 20
/** Shape of the lowest speed between the start and the limit (CONTAIN in control.rs). */
const CONTAIN = 1.5

/** A temperature on the way to the limit and the speed the fan has there at least. */
export function halfWay(s: TempSettings): { temp: number; rpm: number } {
    const temp = Math.round(s.startTemp + 0.6 * (s.maxTemp - s.startTemp))
    const way = (temp - s.startTemp) / (s.maxTemp - s.startTemp)
    const rpm = s.minRpm + Math.max(s.maxRpm - s.minRpm, 0) * way ** CONTAIN
    return { temp, rpm: Math.round(rpm / 100) * 100 }
}

export interface TempSettings {
    startTemp: number
    maxTemp: number
    minRpm: number
    maxRpm: number
    useGpuTemp: boolean
}

export interface Preset {
    name: string
    cpuRpm: number
    gpuRpm: number
}

// The profiles of the original app (levels 0f0f, 1e1e, 2828, 3232) as starting
// points the user can adjust per fan. Its "Off" (0000) was the BIOS curve,
// which is the Auto mode here.
export const presets: Preset[] = [
    { name: "Quiet", cpuRpm: 1500, gpuRpm: 1500 },
    { name: "Default", cpuRpm: 3000, gpuRpm: 3000 },
    { name: "Performance", cpuRpm: 4000, gpuRpm: 4000 },
    { name: "Extreme", cpuRpm: 5000, gpuRpm: 5000 },
]

/** "eco" is what saved profiles call it; the BIOS profile is HP's Quiet. */
export const powerModes: Record<PowerMode, string> = {
    eco: "Quiet",
    "omen-eco": "Eco",
    balanced: "Balanced",
    performance: "Performance",
}

export function clampRpm(value: number): number {
    if (!Number.isFinite(value)) return RPM_MIN
    const stepped = Math.round(value / RPM_STEP) * RPM_STEP
    return Math.min(RPM_MAX, Math.max(RPM_MIN, stepped))
}

/** Keeps a start temperature inside what its limit allows. */
export function clampStart(value: unknown, maxTemp: number): number {
    const start = typeof value === 'number' && Number.isFinite(value) ? Math.round(value) : maxTemp - RANGE_DEFAULT
    return Math.max(START_MIN, Math.min(maxTemp - RANGE_MIN, start))
}
