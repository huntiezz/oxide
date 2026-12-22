import { Point, Bounds } from "./geometry";

const duration = 180;

/** Return the position of a moving point at time t. */
export function interpolate(a: Point, b: Point, t: number): Point {
    const progress = 1 - (1 - t) ** 3;
    return {
        x: a.x + (b.x - a.x) * progress,
        y: a.y + (b.y - a.y) * progress,
    };
}

export class Timeline {
    private started = 0;
    private active = false;
    private readonly frames: Point[] = [];

    constructor(private bounds: Bounds) {}

    start(time: number) {
        this.started = time;
        this.active = true;
    }

    tick(time: number): Point {
        const { start, end } = this.bounds;
        const t = Math.min(1, (time - this.started) / duration);
        const point = interpolate(start, end, t);

        if (this.active) {
            this.frames.push(point);
            this.active = t < 1;
        }

        return point;
    }

    get path() {
        return this.frames.map(p => [p.x, p.y]);
    }
}
