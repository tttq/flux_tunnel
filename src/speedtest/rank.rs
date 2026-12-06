//! 节点排序算法。
//!
//! 启用下载测速：下载速度降序 > 丢包率升序 > 平均延迟升序；
//! 禁用下载测速：丢包率升序 > 平均延迟升序。

use std::cmp::Ordering;

use super::history::NodeResult;

pub fn sort_nodes(nodes: &mut [NodeResult], download_enabled: bool) {
    nodes.sort_by(|a, b| {
        let primary = if download_enabled {
            let da = a.download_mbps.unwrap_or(0.0);
            let db = b.download_mbps.unwrap_or(0.0);
            db.partial_cmp(&da).unwrap_or(Ordering::Equal)
        } else {
            Ordering::Equal
        };
        primary
            .then_with(|| {
                a.loss_rate
                    .partial_cmp(&b.loss_rate)
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| {
                a.latency_avg
                    .partial_cmp(&b.latency_avg)
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| a.ip.cmp(&b.ip))
    });
    for (index, node) in nodes.iter_mut().enumerate() {
        node.rank = index + 1;
    }
}
