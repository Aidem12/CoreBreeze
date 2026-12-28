import { invoke } from '@tauri-apps/api/tauri'
import { getVersion } from '@tauri-apps/api/app'
import { db } from './database'
import { Gauge } from './gauge'
import { HistoryChart } from './chart'
import {
    Profile, loadProfiles, saveProfiles, newProfileId, getActiveProfileId, setActiveProfileId, describeProfile,
    DEFAULT_PROFILE_ID, isDefaultProfile, withDefaultProfile, getLearned, setLearned,
} from './profiles'
import {
    Mode, PowerMode, TempSettings, presets, powerModes, clampRpm, clampStart,
    RPM_MIN, RPM_MAX, RPM_STEP, RPM_LOW_WARNING, GAUGE_MAX_RPM,
    TEMP_MIN, TEMP_MAX, START_MIN, RANGE_MIN, halfWay,
} from './modes'

interface FanStatus {
    cpuRpm: number
    gpuRpm: number
    maxFan: boolean
    mode: Mode
    /** In Auto, the app is raising the fans because the BIOS does not. */
    guard: boolean
    targetCpuRpm: number | null
    targetGpuRpm: number | null
    /** Start and limit of the temperature mode in use. */
    tempRange: [number, number] | null
    temps: {
        cpu: number | null
        gpu: number | null
        bios: number | null
        cpuLoad: number | null
        cpuMhz: number | null
        gpuLoad: number | null
    }
    power: PowerMode | null
    /** Games and screen at 60 Hz. */
    limited: boolean
    /** The CPU turbo is off now. */
    turboOff: boolean
    learnedCpuRpm: number | null
    learnedGpuRpm: number | null
}

type View = 'auto' | 'manual' | 'temp'

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id)! as T

// ---------- Elements ----------

const modeButtons: Record<View, HTMLButtonElement> = {
    auto: $('mode-auto'),
    manual: $('mode-manual'),
    temp: $('mode-temp'),
}
const powerButtons: Record<PowerMode, HTMLButtonElement> = {
    eco: $('power-eco'),
    'omen-eco': $('power-omen-eco'),
    balanced: $('power-balanced'),
    performance: $('power-performance'),
}
const limitButtons = { on: $<HTMLButtonElement>('limit-on'), off: $<HTMLButtonElement>('limit-off') }
const turboButtons = { on: $<HTMLButtonElement>('turbo-on'), off: $<HTMLButtonElement>('turbo-off') }
const maxSwitch = $<HTMLInputElement>('max-switch')

const fans = {
    cpu: {
        range: $<HTMLInputElement>('cpu-range'), number: $<HTMLInputElement>('cpu-number'),
        live: $('cpu-live'), temp: $('cpu-temp'), gauge: new Gauge($('gauge-cpu'), GAUGE_MAX_RPM),
        chart: new HistoryChart($<HTMLCanvasElement>('cpu-chart')),
        bigTemp: $('cpu-temp-big'), load: $('cpu-load'), minmax: $('cpu-minmax'),
    },
    gpu: {
        range: $<HTMLInputElement>('gpu-range'), number: $<HTMLInputElement>('gpu-number'),
        live: $('gpu-live'), temp: $('gpu-temp'), gauge: new Gauge($('gauge-gpu'), GAUGE_MAX_RPM),
        chart: new HistoryChart($<HTMLCanvasElement>('gpu-chart')),
        bigTemp: $('gpu-temp-big'), load: $('gpu-load'), minmax: $('gpu-minmax'),
    },
}
type FanKey = keyof typeof fans

const linkFans = $<HTMLInputElement>('link-fans')
const applyButton = $<HTMLButtonElement>('apply-button')
const autoApply = $<HTMLButtonElement>('auto-apply')
const resetButton = $<HTMLButtonElement>('reset-button')
const statusText = $('status')
const presetBox = $('presets')
const logBox = $('log')
const logPanel = $('log-panel')
const logToggle = $<HTMLButtonElement>('log-toggle')

const tempRange = $<HTMLInputElement>('temp-range')
const tempValue = $('temp-value')
const tempStart = $<HTMLInputElement>('temp-start')
const tempMinRpm = $<HTMLInputElement>('temp-min-rpm')
const tempMaxRpm = $<HTMLInputElement>('temp-max-rpm')
const tempUseGpu = $<HTMLInputElement>('temp-use-gpu')
const tempHint = $('temp-hint')
const tempApply = $<HTMLButtonElement>('temp-apply')

const autoSubtitle = $('auto-subtitle')

const profileList = $('profile-list')
const profileForm = $<HTMLFormElement>('profile-form')
const profileName = $<HTMLInputElement>('profile-name')
const profileNew = $<HTMLButtonElement>('profile-new')
const profileTools = $('profile-tools')

// The version of the running program, not of this page
getVersion().then(version => { $('version').textContent = `v${version}` }).catch(() => {})

// ---------- Log ----------

const LOG_LINES = 300

function log(message: string) {
    const time = new Date().toLocaleTimeString()
    const lines = (logBox.textContent ? logBox.textContent.split('\n') : [])
    lines.push(`[${time}] ${message}`)
    logBox.textContent = lines.slice(-LOG_LINES).join('\n')
    logBox.scrollTop = logBox.scrollHeight
}

/** Moves the backend's events (commands sent, BIOS replies, PowerShell output) into the log. */
async function pullBackendLog() {
    try {
        const lines = await invoke<string[]>('take_log')
        for (const line of lines) log(line)
    } catch (error) {
        log(`Could not read the backend log: ${error}`)
    }
}

let lastStatus = ''

function showStatus(message: string, isError = false) {
    if (message !== lastStatus) log(isError ? `Error: ${message}` : message)
    lastStatus = message
    statusText.textContent = message
    statusText.classList.toggle('error', isError)
    // Errors open the log so the details are in view
    if (isError) setLogOpen(true)
}

function setLogOpen(open: boolean) {
    logPanel.classList.toggle('open', open)
    logToggle.textContent = open ? 'Log ▾' : 'Log ▸'
}

// ---------- State shown ----------

/** What the fans are doing, as the backend reports it. Only shown, never saved. */
let activeMode: Mode = 'auto'
/** What the user picked, by hand or with a profile. This is what profiles save. */
const chosen: { power: PowerMode | null, limited: boolean, turbo: boolean, fan: Mode } = { power: null, limited: false, turbo: false, fan: 'auto' }

/** Marks what the fans are doing right now. */
function showMode(mode: Mode) {
    activeMode = mode
    for (const [key, button] of Object.entries(modeButtons)) {
        button.classList.toggle('active', key === mode)
    }
    maxSwitch.checked = mode === 'max'
}

/** Shows the settings of one mode (without applying it). */
function showView(view: View) {
    document.body.classList.remove('view-auto', 'view-manual', 'view-temp')
    document.body.classList.add(`view-${view}`)
    for (const [key, button] of Object.entries(modeButtons)) {
        button.classList.toggle('selected', key === view)
    }
}

function showPower(mode: PowerMode | null) {
    for (const [key, button] of Object.entries(powerButtons)) {
        button.classList.toggle('active', key === mode)
    }
    // Auto uses the fan curve of the performance profile
    autoSubtitle.textContent = mode ? `BIOS curve of ${powerModes[mode]}` : 'BIOS curve of the profile'
}

/** What the screen reaches without the limit, once Windows tells it. */
let screenHz = 'Normal'

function showLimits(limited: boolean, turboOff: boolean) {
    limitButtons.on.classList.toggle('active', limited)
    limitButtons.off.classList.toggle('active', !limited)
    turboButtons.off.classList.toggle('active', turboOff)
    turboButtons.on.classList.toggle('active', !turboOff)
    $('limit-hint').textContent = limited ? '60 FPS: restart a game that was open.'
        : turboOff ? 'No turbo: cooler, lower top speed.'
        : 'Turbo on: faster and hotter.'
}

/** The fixed line at the top: what the backend has on, not what was clicked. */
function showCurrent(status: FanStatus | null) {
    if (!status) {
        $('current-fan').textContent = 'BIOS (sleeping or waking up)'
        return
    }
    $('current-power').textContent = (status.power ? powerModes[status.power] : 'not set') + (status.turboOff ? '' : ' · turbo') + (status.limited ? ' · 60 Hz' : '')
    showLimits(status.limited, status.turboOff)
    const { mode, tempRange, targetCpuRpm, targetGpuRpm } = status
    $('current-fan').textContent = {
        auto: status.guard ? `Auto · protection ${targetCpuRpm} / ${targetGpuRpm} RPM` : 'Auto (BIOS curve)',
        manual: `Manual ${targetCpuRpm} / ${targetGpuRpm} RPM`,
        temp: `Temperature ${tempRange?.join('-')} °C`,
        max: 'Max fan',
    }[mode]
}

/** Shows a temperature, coloured by how close it is to the limit in use. */
function showTemp(fan: FanKey, value: number | null) {
    const limit = activeMode === 'temp' ? readTempForm().maxTemp : 85
    for (const box of [fans[fan].temp, fans[fan].bigTemp]) {
        box.classList.toggle('warm', value !== null && value >= limit - 10 && value < limit)
        box.classList.toggle('hot', value !== null && value >= limit)
    }
    fans[fan].temp.textContent = value === null ? '– °C' : `${value} °C`
    fans[fan].bigTemp.textContent = value === null ? '–°' : `${value}°`
}

function showCpuSpeed(mhz: number | null) {
    $('cpu-ghz').textContent = mhz === null ? '– GHz' : `${(mhz / 1000).toFixed(1)} GHz`
}

function showFan(fan: FanKey, rpm: number | null, temp: number | null, load: number | null) {
    const f = fans[fan]
    f.live.textContent = rpm === null ? '–' : String(rpm)
    f.gauge.set(rpm)
    showTemp(fan, temp)
    f.load.textContent = load === null ? '– %' : `${load} %`
    f.chart.push(temp, load)
    const range = f.chart.range()
    f.minmax.textContent = range ? `Min ${range[0]}°   Max ${range[1]}°` : ''
}

// ---------- Manual speeds ----------

function getSpeed(fan: FanKey) {
    return clampRpm(Number(fans[fan].range.value))
}

function setSpeed(fan: FanKey, rpm: number) {
    const value = String(clampRpm(rpm))
    fans[fan].range.value = value
    fans[fan].number.value = value
}

// ---------- Temperature settings ----------

function readTempForm(): TempSettings {
    const minRpm = clampRpm(Number(tempMinRpm.value))
    const maxRpm = clampRpm(Number(tempMaxRpm.value))
    const maxTemp = Math.min(TEMP_MAX, Math.max(TEMP_MIN, Math.round(Number(tempRange.value))))
    return {
        startTemp: clampStart(tempStart.value ? Number(tempStart.value) : null, maxTemp),
        maxTemp,
        minRpm: Math.min(minRpm, maxRpm),
        maxRpm,
        useGpuTemp: tempUseGpu.checked,
    }
}

function fillTempForm(settings: TempSettings) {
    tempRange.value = String(settings.maxTemp)
    tempStart.value = String(settings.startTemp)
    tempMinRpm.value = String(settings.minRpm)
    tempMaxRpm.value = String(settings.maxRpm)
    tempUseGpu.checked = settings.useGpuTemp
    updateTempHint()
}

function updateTempHint() {
    const s = readTempForm()
    const half = halfWay(s)
    tempValue.textContent = String(s.maxTemp)
    tempHint.textContent =
        `About ${half.rpm} RPM at ${half.temp} °C and ${s.maxRpm} at ${s.maxTemp} °C; above that it opens to full speed.`
}

// ---------- Actions ----------

/** Actions clicked and not finished yet. */
let pending = 0
/** Actions finished so far: a status asked for before one of them is old. */
let finished = 0
let queue: Promise<void> = Promise.resolve()

/** Runs the actions one at a time, in the order they were clicked, and reports
 * their errors. A click made while another action runs waits for its turn. */
function run(action: () => Promise<void>) {
    pending++
    queue = queue.then(async () => {
        try {
            await action()
        } catch (error) {
            showStatus(String(error), true)
        }
        pending--
        finished++
        await pullBackendLog()
        await refreshCurrent()
    })
    return queue
}

async function applyManual(cpuRpm: number, gpuRpm: number, ask = true) {
    log(`Clicked: Manual (CPU ${cpuRpm} RPM, GPU ${gpuRpm} RPM)`)
    const lowest = Math.min(cpuRpm, gpuRpm)
    if (ask && lowest < RPM_LOW_WARNING &&
        !confirm(`Below ${RPM_LOW_WARNING} RPM the fans may barely cool. Continue?`)) return

    // A profile applied since the click may have moved the sliders
    setSpeed('cpu', cpuRpm)
    setSpeed('gpu', gpuRpm)
    await invoke('set_fan_speeds', { cpuRpm, gpuRpm })
    chosen.fan = 'manual'
    db.setSpeeds(cpuRpm, gpuRpm)
    db.setMode('manual')
    showMode('manual')
    showView('manual')
    showStatus(`Manual · CPU ${cpuRpm} RPM · GPU ${gpuRpm} RPM`)
}

async function applyTemp(settings: TempSettings) {
    log(`Clicked: Temperature (${settings.startTemp}-${settings.maxTemp} °C, ${settings.minRpm}-${settings.maxRpm} RPM)`)
    fillTempForm(settings)
    const learned = getLearned(activeProfile ?? '', settings)
    await invoke('set_temp_mode', { ...settings, learnedCpuRpm: learned.cpuRpm, learnedGpuRpm: learned.gpuRpm })
    chosen.fan = 'temp'
    db.setTempSettings(settings)
    db.setMode('temp')
    showMode('temp')
    showView('temp')
    showStatus(`Temperature · holding CPU${settings.useGpuTemp ? ' and GPU' : ''} within ${settings.startTemp}-${settings.maxTemp} °C`)
}

async function applyAuto() {
    log('Clicked: Auto')
    await invoke('set_auto')
    chosen.fan = 'auto'
    db.setMode('auto')
    showMode('auto')
    showView('auto')
    showStatus('Auto · the BIOS controls the fans')
}

async function applyMax(on: boolean) {
    log(`Clicked: Max fan ${on ? 'on' : 'off'}`)
    await invoke('set_max_fan', { on })
    chosen.fan = on ? 'max' : 'auto'
    db.setMode(on ? 'max' : 'auto')
    showMode(on ? 'max' : 'auto')
    showStatus(on ? 'Max fan · both fans at full speed' : 'Auto · the BIOS controls the fans')
}

async function applyPower(mode: PowerMode) {
    log(`Clicked: Power mode ${powerModes[mode]}`)
    await invoke('set_power_mode', { mode })
    chosen.power = mode
    db.setPower(mode)
    showPower(mode)
    showStatus(`Power mode · ${powerModes[mode]}`)
}

async function applyLimit(limited: boolean) {
    log(`Clicked: ${limited ? '60 Hz' : screenHz}`)
    chosen.limited = limited
    try {
        await invoke('set_frame_limit', { on: limited })
    } catch (error) {
        if (limited) chosen.limited = false
        throw error
    }
    showLimits(limited, !chosen.turbo)
    showStatus(limited ? 'Games up to 60 FPS · screen at 60 Hz' : 'No 60 Hz limit')
}

async function applyTurbo(on: boolean) {
    log(`Clicked: CPU turbo ${on ? 'on' : 'off'}`)
    await invoke('set_turbo', { on })
    chosen.turbo = on
    showLimits(chosen.limited, !on)
    showStatus(on ? 'CPU turbo on' : 'CPU turbo off · cooler, lower top speed')
}

let lastReading = ''

/** Keeps the speeds the temperature mode found with the profile in use. */
function rememberLearned(status: FanStatus) {
    if (!activeProfile || chosen.fan !== 'temp' || status.mode !== 'temp') return
    const profile = profiles.find(p => p.id === activeProfile)
    // Trying out other temperatures does not replace what the profile knows
    if (!profile || hasUnsavedChanges(profile)) return
    const known = getLearned(profile.id, profile.temp)
    const cpuRpm = status.learnedCpuRpm ?? known.cpuRpm
    const gpuRpm = status.learnedGpuRpm ?? known.gpuRpm
    if (cpuRpm !== known.cpuRpm || gpuRpm !== known.gpuRpm) setLearned(profile.id, profile.temp, { cpuRpm, gpuRpm })
}

/** Updates the fixed line right after a click, without waiting for the next reading. */
async function refreshCurrent() {
    const before = finished
    try {
        const status = await invoke<FanStatus | null>('get_status')
        if (!pending && finished === before) showCurrent(status)
    } catch {
        // refreshStatus reports it
    }
}

async function refreshStatus() {
    if (pending) return
    const before = finished
    try {
        const status = await invoke<FanStatus | null>('get_status')
        // A click changed things meanwhile
        if (pending || finished !== before) return await pullBackendLog()
        showCurrent(status)
        // No readings around a sleep
        if (!status) return await pullBackendLog()
        rememberLearned(status)
        const t = status.temps
        showFan('cpu', status.cpuRpm, t.cpu ?? t.bios, t.cpuLoad)
        showCpuSpeed(t.cpuMhz)
        showFan('gpu', status.gpuRpm, t.gpu, t.gpuLoad)
        if (status.mode !== activeMode) showMode(status.mode)

        // Log readings only when they change, not every 2 s
        const show = (v: number | null, unit: string) => v === null ? '?' : `${v}${unit}`
        const reading = `Reading: CPU ${show(t.cpu, ' °C')} ${show(t.cpuLoad, '%')} ${status.cpuRpm} RPM · ` +
            `GPU ${show(t.gpu, ' °C')} ${show(t.gpuLoad, '%')} ${status.gpuRpm} RPM · BIOS sensor ${show(t.bios, ' °C')}`
        if (reading !== lastReading) log(reading)
        lastReading = reading
    } catch (error) {
        showFan('cpu', null, null, null)
        showCpuSpeed(null)
        showFan('gpu', null, null, null)
        $('current-power').textContent = $('current-fan').textContent = 'unknown'
        lastReading = ''
        showStatus(String(error), true)
    }
    await pullBackendLog()
}

// ---------- Wiring ----------

for (const key of Object.keys(fans) as FanKey[]) {
    const other: FanKey = key === 'cpu' ? 'gpu' : 'cpu'
    const { range, number } = fans[key]
    for (const input of [range, number]) {
        input.min = String(RPM_MIN)
        input.max = String(RPM_MAX)
        input.step = String(RPM_STEP)
    }
    range.addEventListener('input', () => {
        setSpeed(key, Number(range.value))
        if (linkFans.checked) setSpeed(other, Number(range.value))
    })
    number.addEventListener('change', () => {
        setSpeed(key, Number(number.value))
        if (linkFans.checked) setSpeed(other, getSpeed(key))
    })
}

// Presets only fill in the sliders; Apply sends them
for (const preset of presets) {
    const button = document.createElement('button')
    button.className = 'preset'
    button.textContent = preset.name
    button.title = `CPU ${preset.cpuRpm} · GPU ${preset.gpuRpm} RPM`
    button.addEventListener('click', () => {
        log(`Preset ${preset.name}: CPU ${preset.cpuRpm} RPM, GPU ${preset.gpuRpm} RPM (press Apply to send)`)
        setSpeed('cpu', preset.cpuRpm)
        setSpeed('gpu', preset.gpuRpm)
        renderProfiles()
    })
    presetBox.appendChild(button)
}

tempRange.min = String(TEMP_MIN)
tempRange.max = String(TEMP_MAX)
tempRange.step = '1'
tempStart.min = String(START_MIN)
tempStart.max = String(TEMP_MAX - RANGE_MIN)
for (const input of [tempRange, tempStart]) {
    input.addEventListener('change', () => { tempStart.value = String(readTempForm().startTemp); updateTempHint() })
}
for (const input of [tempMinRpm, tempMaxRpm]) {
    input.min = String(RPM_MIN)
    input.max = String(RPM_MAX)
    input.step = String(RPM_STEP)
    input.addEventListener('change', () => { input.value = String(clampRpm(Number(input.value))); updateTempHint() })
}
for (const input of [tempRange, tempStart, tempMinRpm, tempMaxRpm, tempUseGpu]) input.addEventListener('input', updateTempHint)

modeButtons.auto.addEventListener('click', () => showView('auto'))
modeButtons.manual.addEventListener('click', () => showView('manual'))
modeButtons.temp.addEventListener('click', () => showView('temp'))
/** A change made by hand. The selected profile stays selected (shown as
 * changed) until Update saves the change into it or another profile is picked. */
function manualChange(action: () => Promise<void>) {
    return run(async () => {
        await action()
        renderProfiles()
    })
}

autoApply.addEventListener('click', () => manualChange(applyAuto))
// The values are read at the click: the action may have to wait for its turn
applyButton.addEventListener('click', () => {
    const cpuRpm = getSpeed('cpu'), gpuRpm = getSpeed('gpu')
    manualChange(() => applyManual(cpuRpm, gpuRpm))
})
tempApply.addEventListener('click', () => {
    const settings = readTempForm()
    manualChange(() => applyTemp(settings))
})
maxSwitch.addEventListener('change', () => {
    const on = maxSwitch.checked
    maxSwitch.checked = activeMode === 'max' // follow the result, not the click
    manualChange(() => applyMax(on))
})
// Start with Windows: the backend adds or removes a logon task
const autostartSwitch = $('autostart-switch') as HTMLInputElement
autostartSwitch.addEventListener('change', () => run(async () => {
    const on = autostartSwitch.checked
    try {
        autostartSwitch.checked = await invoke<boolean>('set_autostart', { on })
        showStatus(autostartSwitch.checked
            ? 'CoreBreeze will start in the tray when you sign in to Windows'
            : 'CoreBreeze will not start with Windows')
    } catch (e) {
        autostartSwitch.checked = !on
        showStatus(`Could not change Start with Windows: ${e}`, true)
    }
}))
invoke<boolean>('get_autostart').then(on => { autostartSwitch.checked = on }).catch(() => {})

for (const [mode, button] of Object.entries(powerButtons) as [PowerMode, HTMLButtonElement][]) {
    button.addEventListener('click', () => manualChange(() => applyPower(mode)))
}

limitButtons.on.addEventListener('click', () => manualChange(() => applyLimit(true)))
limitButtons.off.addEventListener('click', () => manualChange(() => applyLimit(false)))
turboButtons.on.addEventListener('click', () => manualChange(() => applyTurbo(true)))
turboButtons.off.addEventListener('click', () => manualChange(() => applyTurbo(false)))
invoke<number[]>('screen_rates').then(rates => {
    const highest = Math.max(...rates)
    if (highest > 60) screenHz = limitButtons.off.textContent = `${highest} Hz`
}).catch(() => {})

// ---------- My profiles ----------

// Default starts from the settings earlier versions kept
let profiles = withDefaultProfile(loadProfiles(), {
    power: db.getPower(),
    limited: false,
    turbo: false,
    fan: db.getMode(),
    manual: db.getSpeeds(),
    temp: db.getTempSettings(),
})
saveProfiles(profiles)
let activeProfile: string | null = null
/** What the name form is for: a new profile, or renaming the active one. */
let formPurpose: 'new' | 'rename' = 'new'

function showActiveProfile(id: string | null) {
    activeProfile = id
    setActiveProfileId(id)
    renderProfiles()
}

/** While Default is selected, every change goes straight into it. */
function autosaveDefault() {
    if (activeProfile !== DEFAULT_PROFILE_ID) return
    const index = profiles.findIndex(isDefaultProfile)
    if (index < 0 || !hasUnsavedChanges(profiles[index])) return
    profiles[index] = currentSettings(profiles[index].id, profiles[index].name)
    saveProfiles(profiles)
}

function renderProfiles() {
    autosaveDefault()
    profileList.replaceChildren(...profiles.map(profile => {
        const chip = document.createElement('button')
        chip.className = 'chip profile'
        chip.classList.toggle('default', isDefaultProfile(profile))
        const active = profile.id === activeProfile
        const changed = active && hasUnsavedChanges(profile)
        chip.classList.toggle('active', active)
        chip.classList.toggle('changed', changed)
        chip.textContent = changed ? `${profile.name} •` : profile.name
        chip.title = describeProfile(profile) + (isDefaultProfile(profile)
            ? '\nSaves every change by itself'
            : changed ? '\nChanged since it was saved: Update saves the changes' : '')
        chip.addEventListener('click', () => run(() => applyProfile(profile)))
        return chip
    }))
    const active = profiles.find(p => p.id === activeProfile)
    // Default cannot be updated, renamed or deleted: it saves itself
    profileTools.hidden = !active || isDefaultProfile(active) || !profileForm.hidden
    $('profile-autosave').hidden = !isDefaultProfile(active) || !profileForm.hidden
    $('profile-update').classList.toggle('primary', !!active && hasUnsavedChanges(active))
    updateTrayTooltip(active)
}

let trayTooltip = ''

/** Hovering the tray icon shows the selected profile and what is running. */
function updateTrayTooltip(active: Profile | undefined) {
    const changed = !!active && !isDefaultProfile(active) && hasUnsavedChanges(active)
    const name = active ? `${active.name}${changed ? ' (not saved)' : ''}` : 'none'
    const running = describeProfile(currentSettings(active?.id ?? '', active?.name ?? ''))
    const text = `CoreBreeze · Profile: ${name}\n${running}`
    if (text === trayTooltip) return
    trayTooltip = text
    invoke('set_tray_tooltip', { text }).catch(() => { trayTooltip = '' })
}

/** The settings as a profile: the performance profile and fan mode the user
 * picked, and the values in the Manual and Temperature panels (even if not
 * applied yet). */
function currentSettings(id: string, name: string): Profile {
    return {
        id,
        name,
        power: chosen.power,
        limited: chosen.limited,
        turbo: chosen.turbo,
        fan: chosen.fan,
        manual: { cpuRpm: getSpeed('cpu'), gpuRpm: getSpeed('gpu') },
        temp: readTempForm(),
    }
}

function hasUnsavedChanges(profile: Profile) {
    const now = currentSettings(profile.id, profile.name)
    const settings = (p: Profile) => JSON.stringify([p.power, p.limited, p.turbo, p.fan, p.manual, p.temp])
    return settings(now) !== settings(profile)
}

// Any edit in the panels may change whether the profile has unsaved changes
document.addEventListener('input', () => renderProfiles())
document.addEventListener('change', () => renderProfiles())

async function applyProfile(profile: Profile) {
    log(`Profile "${profile.name}": ${describeProfile(profile)}`)
    // First the whole choice, at once: if the BIOS then fails, or something else
    // changes the fans, no profile is saved with a mix of two
    chosen.power = profile.power
    chosen.limited = profile.limited
    chosen.turbo = profile.turbo
    chosen.fan = profile.fan
    setSpeed('cpu', profile.manual.cpuRpm)
    setSpeed('gpu', profile.manual.gpuRpm)
    db.setSpeeds(profile.manual.cpuRpm, profile.manual.gpuRpm)
    fillTempForm(profile.temp)
    db.setTempSettings(profile.temp)
    showActiveProfile(profile.id)

    if (profile.power) await applyPower(profile.power)
    if (profile.fan === 'manual') await applyManual(profile.manual.cpuRpm, profile.manual.gpuRpm, false)
    else if (profile.fan === 'temp') await applyTemp(profile.temp)
    else if (profile.fan === 'max') await applyMax(true)
    else await applyAuto()
    await applyTurbo(profile.turbo)
    // Last: without an NVIDIA driver it fails, and the fans matter more
    await applyLimit(profile.limited)
    showStatus(`Profile ${profile.name} · ${describeProfile(profile)}`)
}

function openNameForm(purpose: 'new' | 'rename') {
    formPurpose = purpose
    const active = profiles.find(p => p.id === activeProfile)
    profileName.value = purpose === 'rename' && active ? active.name : ''
    profileForm.hidden = false
    profileNew.hidden = true
    renderProfiles()
    profileName.focus()
    profileName.select()
}

function closeNameForm() {
    profileForm.hidden = true
    profileNew.hidden = false
    renderProfiles()
}

profileNew.addEventListener('click', () => openNameForm('new'))
$('profile-rename').addEventListener('click', () => openNameForm('rename'))
$('profile-cancel').addEventListener('click', closeNameForm)
profileName.addEventListener('keydown', e => { if (e.key === 'Escape') closeNameForm() })

profileForm.addEventListener('submit', e => {
    e.preventDefault()
    const name = profileName.value.trim()
    if (!name) return profileName.focus()
    const clash = profiles.find(p => p.name.toLowerCase() === name.toLowerCase() &&
        !(formPurpose === 'rename' && p.id === activeProfile))
    if (clash) {
        showStatus(`There is already a profile called ${clash.name}`, true)
        return profileName.focus()
    }
    if (formPurpose === 'rename') {
        const active = profiles.find(p => p.id === activeProfile)
        if (active) {
            log(`Profile "${active.name}" renamed to "${name}"`)
            active.name = name
        }
    } else {
        const profile = currentSettings(newProfileId(), name)
        profiles.push(profile)
        activeProfile = profile.id
        log(`Profile "${name}" saved: ${describeProfile(profile)}`)
        showStatus(`Profile ${name} saved`)
    }
    saveProfiles(profiles)
    closeNameForm()
    showActiveProfile(activeProfile)
})

$('profile-update').addEventListener('click', () => {
    const index = profiles.findIndex(p => p.id === activeProfile)
    if (index < 0) return
    profiles[index] = currentSettings(profiles[index].id, profiles[index].name)
    saveProfiles(profiles)
    log(`Profile "${profiles[index].name}" updated: ${describeProfile(profiles[index])}`)
    showStatus(`Profile ${profiles[index].name} updated`)
    renderProfiles()
})

$('profile-delete').addEventListener('click', () => {
    const profile = profiles.find(p => p.id === activeProfile)
    if (!profile || isDefaultProfile(profile)) return
    if (!confirm(`Delete the profile "${profile.name}"? Default will be applied.`)) return
    profiles = profiles.filter(p => p.id !== profile.id)
    saveProfiles(profiles)
    setLearned(profile.id, profile.temp, null)
    log(`Profile "${profile.name}" deleted`)
    const fallback = profiles.find(isDefaultProfile)!
    run(() => applyProfile(fallback))
})

logToggle.addEventListener('click', () => setLogOpen(!logPanel.classList.contains('open')))
$('log-clear').addEventListener('click', () => { logBox.textContent = '' })
$('log-file').addEventListener('click', () => {
    invoke('show_log_file').catch(error => showStatus(`Could not show the log file: ${error}`, true))
})
$('log-copy').addEventListener('click', async () => {
    try {
        await navigator.clipboard.writeText(logBox.textContent ?? '')
        log('Log copied to the clipboard')
    } catch {
        log('Could not copy: select the text and press Ctrl+C')
    }
})

// Puts Default back to its first settings (Auto, power left as it is) and
// applies it. The user's own profiles are kept.
resetButton.addEventListener('click', () => run(async () => {
    db.deleteAll()
    const index = profiles.findIndex(isDefaultProfile)
    profiles[index] = {
        ...profiles[index],
        power: null,
        limited: false,
        turbo: false,
        fan: 'auto',
        manual: db.getSpeeds(),
        temp: db.getTempSettings(),
    }
    saveProfiles(profiles)
    showPower(null)
    log('Default profile reset')
    await applyProfile(profiles[index])
}))

window.addEventListener('load', async () => {
    log('CoreBreeze started')
    const { cpuRpm, gpuRpm } = db.getSpeeds()
    setSpeed('cpu', cpuRpm)
    setSpeed('gpu', gpuRpm)
    fillTempForm(db.getTempSettings())
    showMode('auto')
    showPower(null)
    renderProfiles()

    // Re-apply the profile in use last time, or Default
    const startup = profiles.find(p => p.id === getActiveProfileId()) ?? profiles.find(isDefaultProfile)!
    showView(startup.fan === 'max' ? 'auto' : startup.fan)
    await run(() => applyProfile(startup))

    refreshStatus()
    setInterval(refreshStatus, 2000)
})
