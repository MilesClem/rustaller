use rustaller::model::{InstallPlan, Target};

#[test]
fn gentoo_init_is_fixed_to_openrc() {
    let plan = InstallPlan::new(Target::Gentoo);
    plan.validate().unwrap();
    assert_eq!(plan.target.init_system(), Some("OpenRC"));
    assert!(plan.target.uses_openrc());
    assert_eq!(
        plan.post_install.prepare(plan.target).unwrap().kernel,
        rustaller::postinstall::required_kernel(plan.target).unwrap()
    );
}
