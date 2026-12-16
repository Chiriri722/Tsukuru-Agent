// Loaded as a local script before the RPG and Wolf renderers.
function createProgressEstimate() {
    let started = 0
    let first = 0
    let previous = 0
    return (percent: number, now: number, english: boolean) => {
        // Each native stage has its own 0..100 range. Ignore the first sample and restarts.
        if (percent <= 0 || percent >= 100 || !previous || percent < previous) {
            started = now
            first = percent
            previous = percent >= 100 ? 0 : percent
            return ''
        }
        previous = percent
        const elapsed = (now - started) / 1000
        if (elapsed < 1 || percent <= first) return ''
        const seconds = Math.ceil(elapsed * (100 - percent) / (percent - first))
        if (!Number.isFinite(seconds) || seconds < 1) return ''
        const hours = Math.floor(seconds / 3600)
        const minutes = Math.floor(seconds / 60) % 60
        const time = [
            hours ? hours + (english ? 'h' : '시간') : '',
            minutes ? minutes + (english ? 'm' : '분') : '',
            (seconds % 60) + (english ? 's' : '초'),
        ].filter(Boolean).join(' ')
        return ' ' + time + (english ? ' remaining' : ' 남음')
    }
}
