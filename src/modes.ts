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
export type PowerMode = "eco" | "balanced" | "performance"

// Temperature mode limits (the backend checks them too)
export const TEMP_MIN = 50
export const TEMP_MAX = 95
/** The fans start rising this many degrees below the limit (RAMP_DEGREES in control.rs). */
export const RAMP_DEGREES = 20

export interface TempSettings {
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

export const powerModes: Record<PowerMode, string> = {
    eco: "Eco",
    balanced: "Balanced",
    performance: "Performance",
}

export function clampRpm(value: number): number {
    if (!Number.isFinite(value)) return RPM_MIN
    const stepped = Math.round(value / RPM_STEP) * RPM_STEP
    return Math.min(RPM_MAX, Math.max(RPM_MIN, stepped))
}
