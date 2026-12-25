import { Mode, PowerMode, TempSettings, clampRpm, clampStart, powerModes, TEMP_MIN, TEMP_MAX } from "./modes"

const DEFAULT_TEMP: TempSettings = { startTemp: 60, maxTemp: 80, minRpm: 2000, maxRpm: 5000, useGpuTemp: true }

// Remembers the last choice so it can be applied again at startup.
class DB {

    constructor() {
        if (!("mode" in localStorage) || !["auto", "manual", "temp", "max"].includes(localStorage.getItem("mode")!)) {
            localStorage.setItem("mode", "auto")
        }
        if (!("cpuRpm" in localStorage)) localStorage.setItem("cpuRpm", "3000")
        if (!("gpuRpm" in localStorage)) localStorage.setItem("gpuRpm", "3000")
        // Settings from the old profile-based version
        localStorage.removeItem("turbo")
    }

    getMode(): Mode {
        return localStorage.getItem("mode") as Mode
    }

    setMode(value: Mode) {
        localStorage.setItem("mode", value)
    }

    getSpeeds() {
        return {
            cpuRpm: clampRpm(Number(localStorage.getItem("cpuRpm"))),
            gpuRpm: clampRpm(Number(localStorage.getItem("gpuRpm"))),
        }
    }

    setSpeeds(cpuRpm: number, gpuRpm: number) {
        localStorage.setItem("cpuRpm", String(cpuRpm))
        localStorage.setItem("gpuRpm", String(gpuRpm))
    }

    getTempSettings(): TempSettings {
        try {
            const saved = JSON.parse(localStorage.getItem("temp") ?? "null")
            if (saved) {
                const maxTemp = Math.min(TEMP_MAX, Math.max(TEMP_MIN, Math.round(Number(saved.maxTemp)) || DEFAULT_TEMP.maxTemp))
                return {
                    startTemp: clampStart(saved.startTemp, maxTemp),
                    maxTemp,
                    minRpm: clampRpm(Number(saved.minRpm)),
                    maxRpm: clampRpm(Number(saved.maxRpm)),
                    useGpuTemp: saved.useGpuTemp !== false,
                }
            }
        } catch { /* fall back to the defaults */ }
        return { ...DEFAULT_TEMP }
    }

    setTempSettings(value: TempSettings) {
        localStorage.setItem("temp", JSON.stringify(value))
    }

    /** Null until a power mode is picked in the app. */
    getPower(): PowerMode | null {
        const saved = localStorage.getItem("power")
        return saved && saved in powerModes ? saved as PowerMode : null
    }

    setPower(value: PowerMode) {
        localStorage.setItem("power", value)
    }

    deleteAll() {
        localStorage.removeItem("temp")
        localStorage.removeItem("power")
        localStorage.setItem("mode", "auto")
        localStorage.setItem("cpuRpm", "3000")
        localStorage.setItem("gpuRpm", "3000")
    }
}

export const db = new DB()
