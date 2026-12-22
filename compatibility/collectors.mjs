// esbuild injects this local implementation only into the first-party
// extensions shipped with this build. External extensions retain their own
// dependencies. No event queue, persistent installation ID or network client.
export class TelemetryReporter {
    get telemetryLevel() {return 'off';}
    onDidChangeTelemetryLevel(_listener,_thisArg,disposables) {
        const disposable={dispose(){}};
        disposables?.push(disposable);
        return disposable;
    }
    sendTelemetryEvent(){}
    sendRawTelemetryEvent(){}
    sendDangerousTelemetryEvent(){}
    sendTelemetryErrorEvent(){}
    sendDangerousTelemetryErrorEvent(){}
    async dispose(){}
}
export default TelemetryReporter;
export const TargetPopulation=Object.freeze({
    Public:'public',Insiders:'insider',Team:'team',Internal:'internal'
});
export function getExperimentationService() {
    return {
        initializePromise:Promise.resolve(),
        initialFetch:Promise.resolve(),
        isFlightEnabled(){return false;},
        async isFlightEnabledAsync(){return false;},
        getTreatmentVariable(){return undefined;},
        async getTreatmentVariableAsync(){return undefined;},
        dispose(){}
    };
}
export async function getExperimentationServiceAsync() {
    return getExperimentationService();
}
