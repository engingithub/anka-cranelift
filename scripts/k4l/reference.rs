// Included inside Anka's TC123 test module in the disposable copy only.
// Use its existing publication, registry and callable entry selection.
#[test]
fn k4l_capture() {
    use crate::anka64::dev_runner::DevelopmentRunError as Error;
    use crate::anka64::dev_shell::DevelopmentShellError;
    use crate::anka64::os::k4l as trace;
    trace::save("child.bin", &image().bytes);
    for case in [
        "callable",
        "single-step",
        "no-exec",
        "stale",
        "no-rx",
        "no-read",
        "no-control",
        "bad-layout",
        "bad-entry",
        "mismatched-size",
    ] {
        trace::begin(case);
        let (mut f, mut pm, linked) = placed();
        let mut registry = DevelopmentArtifactRegistry::new();
        registry.register_linked_application(&f, &linked).unwrap();
        let name = "rebuilt-application";
        let key = registry.get(name).unwrap().key;
        let exec = (case != "no-exec").then(DeveloperExecutionAuthority::provision);
        if case == "stale" {
            f.revoke(key.object);
        }
        let before = pm.allocated_count();
        let mut config = DevelopmentRunConfig::default();
        if case == "single-step" {
            config.quantum = 1;
        }
        trace::log(format!(
            "REQUEST object={} generation={} exec={} quantum={}",
            key.object.0,
            key.generation.0,
            exec.is_some(),
            config.quantum
        ));
        let result = dev_runner::run_registered_c_application_with_config(
            &registry,
            exec.as_ref(),
            &mut f,
            &mut pm,
            name,
            config,
        );
        let actual = result.map(|r| r.child_result);
        let expected = match case {
            "no-exec" => Err(Error::DeveloperExecutionAuthorityRequired),
            "stale" => Err(Error::Artifact(
                DevelopmentShellError::StaleArtifactGeneration,
            )),
            "no-control" => Err(Error::SupervisorFailed(ProcessResult::ProtectionFault)),
            "bad-entry" => Err(Error::InvalidArtifactGeometry),
            "mismatched-size" => Ok(ProcessResult::ProtectionFault),
            "callable" | "single-step" => Ok(ProcessResult::Exited(42)),
            _ => Err(Error::SpawnRejected),
        };
        assert_eq!(actual, expected, "{case}");
        assert_eq!(before, pm.allocated_count());
        assert!(f.domains.is_empty());
        trace::log(format!("RETURN {actual:?} domains=0 placement_delta=0"));
        trace::end();
    }
}
