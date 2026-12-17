// Circular RPM gauge: a 270° ring plus a ring of ticks that light up with the speed.

const SWEEP = 0.75 // 270° of the circle
const TICKS = 36
const SVG_NS = 'http://www.w3.org/2000/svg'

export class Gauge {
    private ring: SVGCircleElement
    private ticks: SVGLineElement[] = []
    private circumference: number

    constructor(root: HTMLElement, private maxRpm: number) {
        this.ring = root.querySelector<SVGCircleElement>('.ring')!
        this.circumference = 2 * Math.PI * Number(this.ring.getAttribute('r'))

        // Ticks on an outer ring, over the same 270° (the SVG is rotated 135°)
        const group = root.querySelector('.ticks')!
        for (let i = 0; i < TICKS; i++) {
            const angle = (i / (TICKS - 1)) * SWEEP * 2 * Math.PI
            const line = document.createElementNS(SVG_NS, 'line')
            const [inner, outer] = [84, 94]
            line.setAttribute('x1', String(100 + inner * Math.cos(angle)))
            line.setAttribute('y1', String(100 + inner * Math.sin(angle)))
            line.setAttribute('x2', String(100 + outer * Math.cos(angle)))
            line.setAttribute('y2', String(100 + outer * Math.sin(angle)))
            line.classList.add('tick')
            group.appendChild(line)
            this.ticks.push(line)
        }

        this.ring.style.strokeDasharray = `0 ${this.circumference}`
        root.querySelector<SVGCircleElement>('.ring-bg')!.style.strokeDasharray =
            `${this.circumference * SWEEP} ${this.circumference}`
    }

    set(rpm: number | null) {
        const share = rpm === null ? 0 : Math.min(1, Math.max(0, rpm / this.maxRpm))
        const length = this.circumference * SWEEP * share
        this.ring.style.strokeDasharray = `${length} ${this.circumference}`
        const lit = Math.round(share * TICKS)
        this.ticks.forEach((tick, i) => tick.classList.toggle('on', i < lit))
    }
}
