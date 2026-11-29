//! 通話に入るか・出るか。ふだんは 1 対 1 だけ: オーナーがいて、ほかに誰もいない（bot も数える）ときだけ入り、
//! 誰か来たら出る。`shared` のチャンネルだけは、ほかの人がいても入って居座る（オーナーが決めた場所なので）。
//! どちらでも、聞くのはオーナーの声だけ。

/// サーバーの今の様子（Discord の cache から作る）。
#[derive(Debug, Clone, Default)]
pub struct View {
    /// オーナーがいるボイスチャンネル
    pub owner_channel: Option<u64>,
    /// そのチャンネルにいる、オーナーとこの bot 以外の人数
    pub others_in_owner_channel: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Stay,
    Join(u64),
    Leave,
}

/// `current` はこの bot が今いるチャンネル。`allowed` が空ならどのチャンネルでもよい（ふたりきりのとき）。
/// `shared` は、ほかの人がいても居座るチャンネル（`allowed` に無くても入ってよい）。
pub fn decide(v: &View, current: Option<u64>, allowed: &[u64], shared: &[u64]) -> Action {
    let want = v.owner_channel.filter(|c| {
        shared.contains(c) || ((allowed.is_empty() || allowed.contains(c)) && v.others_in_owner_channel == 0)
    });
    match (want, current) {
        (Some(w), Some(c)) if w == c => Action::Stay,
        (Some(w), _) => Action::Join(w),
        (None, Some(_)) => Action::Leave,
        (None, None) => Action::Stay,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(ch: Option<u64>, others: usize) -> View {
        View { owner_channel: ch, others_in_owner_channel: others }
    }

    #[test]
    fn joins_only_when_alone_with_the_owner() {
        assert_eq!(decide(&v(Some(1), 0), None, &[], &[]), Action::Join(1));
        assert_eq!(decide(&v(Some(1), 0), Some(1), &[], &[]), Action::Stay);
        assert_eq!(decide(&v(Some(1), 1), None, &[], &[]), Action::Stay);
        assert_eq!(decide(&v(None, 0), None, &[], &[]), Action::Stay);
    }

    #[test]
    fn leaves_when_someone_comes_or_the_owner_goes() {
        assert_eq!(decide(&v(Some(1), 1), Some(1), &[], &[]), Action::Leave);
        assert_eq!(decide(&v(None, 0), Some(1), &[], &[]), Action::Leave);
    }

    #[test]
    fn follows_the_owner_to_another_channel_within_the_allowed_list() {
        assert_eq!(decide(&v(Some(2), 0), Some(1), &[], &[]), Action::Join(2));
        assert_eq!(decide(&v(Some(2), 0), Some(1), &[1], &[]), Action::Leave);
        assert_eq!(decide(&v(Some(2), 0), None, &[1, 2], &[]), Action::Join(2));
    }

    #[test]
    fn stays_with_others_only_in_shared_channels() {
        assert_eq!(decide(&v(Some(5), 3), None, &[], &[5]), Action::Join(5));
        assert_eq!(decide(&v(Some(5), 3), Some(5), &[], &[5]), Action::Stay, "誰か来ても居座る");
        assert_eq!(decide(&v(Some(5), 3), Some(5), &[1], &[5]), Action::Stay, "allowed に無くても shared なら");
        assert_eq!(decide(&v(Some(6), 1), Some(5), &[], &[5]), Action::Leave, "shared でないチャンネルは、ふだんどおり");
        assert_eq!(decide(&v(Some(6), 0), Some(5), &[], &[5]), Action::Join(6));
        assert_eq!(decide(&v(None, 0), Some(5), &[], &[5]), Action::Leave, "オーナーが出たら出る");
    }
}
