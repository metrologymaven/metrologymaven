//! A store in which one stage of a run has a result, for the tests of the evaluating commands.

use fid_gdt::chars::dprof::DprofState;
use fid_gdt::chars::interp::RegisterView;
use fid_gdt::chars::record::{AlgorithmRef, EvaluationBasis, InputDigests, ResultRecord, ResultRecordBuilder};
use fid_gdt::chars::record::{ResultStore, StageId};
use fid_io_reg::Principal;

/// The store of a run whose stage `stage-1` has a reading for the characteristic of `of`.
pub fn with_a_stage(of: &ResultRecord, dprof: &DprofState, register: &RegisterView) -> ResultStore {
    let profile = dprof.profiles().next().unwrap().doc();
    let reading = ResultRecordBuilder::new(of.run().clone(), of.characteristic().clone())
        .stage(StageId::parse("stage-1").unwrap())
        .measurand(of.measurand().clone())
        .evaluation_basis(EvaluationBasis::DirectReading)
        .value(of.value())
        .uncertainty(of.uncertainty().clone())
        .bind_decision(None, None)
        .spec(of.spec().clone())
        .algorithm(AlgorithmRef::parse("core.unit.normalise@1.0.0").unwrap())
        .kernel_version(of.kernel_version().clone())
        .input_digests(InputDigests::new(of.input_digests().to_vec()).unwrap())
        .journal_entry(of.journal_entry())
        .interpretation(&[], Some(profile), register)
        .finish()
        .unwrap();
    let mut store = ResultStore::new();
    store.commit(Principal::Human, reading).unwrap();
    store
}
