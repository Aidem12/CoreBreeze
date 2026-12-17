// History chart: load as a filled area, temperature as a line on top.

export const HISTORY_SAMPLES = 90 // 3 minutes at one sample every 2 s

const TEMP_FLOOR = 20
const TEMP_CEILING = 100

interface Sample {
    temp: number | null
    load: number | null
}

export class HistoryChart {
    private samples: Sample[] = []
    private ctx: CanvasRenderingContext2D

    constructor(private canvas: HTMLCanvasElement) {
        this.ctx = canvas.getContext('2d')!
        new ResizeObserver(() => this.draw()).observe(canvas)
    }

    push(temp: number | null, load: number | null) {
        this.samples.push({ temp, load })
        if (this.samples.length > HISTORY_SAMPLES) this.samples.shift()
        this.draw()
    }

    /** Lowest and highest temperature in the history, if any. */
    range(): [number, number] | null {
        const temps = this.samples.map(s => s.temp).filter((t): t is number => t !== null)
        return temps.length ? [Math.min(...temps), Math.max(...temps)] : null
    }

    private draw() {
        const { canvas, ctx } = this
        const ratio = window.devicePixelRatio || 1
        const width = canvas.clientWidth
        const height = canvas.clientHeight
        if (!width || !height) return
        canvas.width = Math.round(width * ratio)
        canvas.height = Math.round(height * ratio)
        ctx.setTransform(ratio, 0, 0, ratio, 0, 0)
        ctx.clearRect(0, 0, width, height)

        // Grid
        ctx.strokeStyle = 'rgba(255, 255, 255, 0.05)'
        ctx.lineWidth = 1
        for (let i = 1; i < 4; i++) {
            const y = Math.round((height * i) / 4) + 0.5
            ctx.beginPath(); ctx.moveTo(0, y); ctx.lineTo(width, y); ctx.stroke()
        }
        for (let i = 1; i < 6; i++) {
            const x = Math.round((width * i) / 6) + 0.5
            ctx.beginPath(); ctx.moveTo(x, 0); ctx.lineTo(x, height); ctx.stroke()
        }

        // Newest sample on the right edge
        const step = width / (HISTORY_SAMPLES - 1)
        const xOf = (i: number) => width - (this.samples.length - 1 - i) * step

        // Load area (0-100 %)
        const yLoad = (load: number) => height - (load / 100) * (height - 4)
        ctx.beginPath()
        let started = false
        let firstX = 0
        let lastX = 0
        this.samples.forEach((s, i) => {
            if (s.load === null) return
            const x = xOf(i)
            if (!started) { ctx.moveTo(x, height); firstX = x; started = true }
            ctx.lineTo(x, yLoad(s.load))
            lastX = x
        })
        if (started) {
            ctx.lineTo(lastX, height)
            ctx.lineTo(firstX, height)
            const fill = ctx.createLinearGradient(0, 0, 0, height)
            fill.addColorStop(0, 'rgba(255, 154, 46, 0.55)')
            fill.addColorStop(1, 'rgba(255, 154, 46, 0.05)')
            ctx.fillStyle = fill
            ctx.fill()
        }

        // Temperature line
        const yTemp = (t: number) => {
            const share = (t - TEMP_FLOOR) / (TEMP_CEILING - TEMP_FLOOR)
            return height - Math.min(1, Math.max(0, share)) * (height - 4) - 2
        }
        ctx.beginPath()
        started = false
        this.samples.forEach((s, i) => {
            if (s.temp === null) { started = false; return }
            const x = xOf(i)
            if (!started) { ctx.moveTo(x, yTemp(s.temp)); started = true }
            else ctx.lineTo(x, yTemp(s.temp))
        })
        ctx.strokeStyle = '#ff4a4a'
        ctx.lineWidth = 2
        ctx.shadowColor = 'rgba(255, 74, 74, 0.6)'
        ctx.shadowBlur = 6
        ctx.stroke()
        ctx.shadowBlur = 0
    }
}
