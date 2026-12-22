import test from 'node:test';
import assert from 'node:assert/strict';
import Reporter,{TelemetryReporter,getExperimentationService,getExperimentationServiceAsync} from '../collectors.mjs';

test('Bundled extensions see disabled reporting and default experiment values',async t=>{
    t.mock.method(globalThis,'fetch',()=>assert.fail('Unexpected transport'));
    assert.equal(Reporter,TelemetryReporter);
    const logger=new Reporter('unused');
    assert.equal(logger.telemetryLevel,'off');
    const disposables=[];
    logger.onDidChangeTelemetryLevel(()=>assert.fail(),undefined,disposables);
    assert.equal(disposables.length,1);
    disposables[0].dispose();
    for(const method of ['sendTelemetryEvent','sendRawTelemetryEvent','sendDangerousTelemetryEvent',
        'sendTelemetryErrorEvent','sendDangerousTelemetryErrorEvent'])
        assert.equal(logger[method]('unused'),undefined);
    await logger.dispose();
    for(const service of [getExperimentationService(),await getExperimentationServiceAsync()]) {
        await service.initialFetch;
        await service.initializePromise;
        assert.equal(service.isFlightEnabled('sample'),false);
        assert.equal(await service.isFlightEnabledAsync('sample'),false);
        assert.equal(service.getTreatmentVariable('test','sample'),undefined);
        assert.equal(await service.getTreatmentVariableAsync('test','sample'),undefined);
    }
});
