import { describe, expect, test } from 'bun:test';
import { create_download_state, mergeDownloadProgress, mergeJdkProgress, ProgressBuffer } from './state';
import type { DownloadProgressPayload, JdkNotificationState } from './state';
import { createListenerRegistry } from './listeners';

const progress = (patch: Partial<DownloadProgressPayload> = {}): DownloadProgressPayload => ({
    versionId: '1.21', installId: 'task-a', phase: 'libraries', name: 'a.jar',
    index: 1, count: 10, bytesDone: 10, bytesTotal: 100, speed: 1, finished: false,
    fileBytesDone: 10, fileSize: 100, reused: false, reusedCount: 0, ...patch,
});
const state = () => create_download_state({ level: 'info', title: '安装', installId: 'task-a' });

describe('task progress reduction', () => {
    test('terminal tasks ignore late progress', () => {
        const d = state();
        d.finished = true;
        mergeDownloadProgress(d, progress());
        expect(d.phase).toBe('versionJson');
        expect(d.phases.libraries.totalFiles).toBe(0);
    });
    test('phases and aggregate bytes cannot regress', () => {
        const d = state();
        mergeDownloadProgress(d, progress({ phase: 'assets', bytesDone: 80 }));
        mergeDownloadProgress(d, progress({ phase: 'libraries', bytesDone: 99 }));
        expect(d.phase).toBe('assets');
        expect(d.bytesDone).toBe(80);
        mergeDownloadProgress(d, progress({ phase: 'assets', bytesDone: 5 }));
        expect(d.bytesDone).toBe(80);
    });
    test('phase completion is sticky and clears file details', () => {
        const d = state();
        mergeDownloadProgress(d, progress());
        mergeDownloadProgress(d, progress({ finished: true }));
        mergeDownloadProgress(d, progress({ index: 0 }));
        expect(d.phases.libraries.finished).toBe(true);
        expect(d.phases.libraries.doneFiles).toBe(10);
        expect(d.phases.libraries.files).toEqual([]);
    });
    test('file display and incoming event storage are bounded', () => {
        const d = state();
        const queue = new ProgressBuffer(32);
        for (let i = 0; i < 2000; i++) {
            mergeDownloadProgress(d, progress({ name: `${i}.jar` }));
            queue.push(progress({ name: `${i}.jar` }));
        }
        expect(d.phases.libraries.files.length).toBe(20);
        expect(queue.size).toBe(32);
    });
    test('buffer coalesces by task, phase and file and retains completion', () => {
        const queue = new ProgressBuffer();
        queue.push(progress({ finished: true, bytesDone: 100 }));
        queue.push(progress({ bytesDone: 5 }));
        queue.push(progress({ installId: 'task-b' }));
        expect(queue.size).toBe(2);
        const events = queue.drain();
        expect(events[events.length - 1]?.finished).toBe(true);
        expect(events[events.length - 1]?.bytesDone).toBe(100);
        expect(queue.size).toBe(0);
    });
    test('JDK phase finished is not task finished; extract cannot regress', () => {
        const d: JdkNotificationState = {
            id: 'jdk-a', vendor: 'temurin', vendorLabel: 'Temurin', featureVersion: 21,
            phase: 'download', fileName: '', bytesDone: 0, bytesTotal: 0, speed: 0, finished: false,
        };
        const event = { id: d.id, vendor: d.vendor, phase: 'download', fileName: 'jdk.zip', bytesDone: 100, bytesTotal: 100, speed: 0, finished: true };
        mergeJdkProgress(d, event);
        expect(d.finished).toBe(false);
        mergeJdkProgress(d, { ...event, phase: 'extract', bytesDone: 0, bytesTotal: 0 });
        mergeJdkProgress(d, event);
        expect(d.phase).toBe('extract');
        expect(d.bytesTotal).toBe(0);
        d.finished = true;
        mergeJdkProgress(d, { ...event, phase: 'extract', bytesDone: 999 });
        expect(d.bytesDone).toBe(0);
    });
});

describe('shared task listener barrier', () => {
    test('concurrent callers share readiness and dispose once', async () => {
        let registrations = 0;
        let disposed = 0;
        const registry = createListenerRegistry([async () => {
            registrations++;
            return () => { disposed++; };
        }]);
        const first = registry.ensure();
        expect(registry.ensure()).toBe(first);
        await first;
        expect(registrations).toBe(1);
        registry.dispose();
        registry.dispose();
        expect(disposed).toBe(1);
    });
    test('partial registration failure rolls back and allows retry', async () => {
        let disposed = 0;
        let fail = true;
        const registry = createListenerRegistry([
            async () => () => { disposed++; },
            async () => { if (fail) throw Error('listen failed'); return () => {}; },
        ]);
        await expect(registry.ensure()).rejects.toThrow('listen failed');
        expect(disposed).toBe(1);
        fail = false;
        await registry.ensure();
        registry.dispose();
        expect(disposed).toBe(2);
    });
    test('unmount during awaited subscription cleans late listener', async () => {
        let resolve!: (unlisten: () => void) => void;
        let disposed = 0;
        const registry = createListenerRegistry([() => new Promise(r => { resolve = r; })]);
        const pending = registry.ensure();
        registry.dispose();
        resolve(() => { disposed++; });
        await expect(pending).rejects.toThrow('任务监听已卸载');
        expect(disposed).toBe(1);
    });
});
