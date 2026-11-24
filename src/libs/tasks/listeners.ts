type Unlisten = () => void;

/** Shared startup barrier with atomic registration and race-safe teardown. */
export function createListenerRegistry(register: (() => Promise<Unlisten>)[]) {
    let ready: Promise<void> | undefined;
    let generation = 0;
    let unlisteners: Unlisten[] = [];

    function dispose(): void {
        generation++;
        ready = undefined;
        for (const unlisten of unlisteners.splice(0)) unlisten();
    }

    function ensure(): Promise<void> {
        if (ready) return ready;
        const current = generation;
        const acquired: Unlisten[] = [];
        const attempt = (async () => {
            try {
                for (const subscribe of register) {
                    const unlisten = await subscribe();
                    acquired.push(unlisten);
                    if (generation !== current) throw new Error('任务监听已卸载，请重试');
                }
                unlisteners = acquired;
            } catch (error) {
                for (const unlisten of acquired) unlisten();
                throw error;
            }
        })();
        ready = attempt;
        void attempt.catch(() => {
            if (ready === attempt) ready = undefined;
        });
        return attempt;
    }
    return { ensure, dispose };
}
