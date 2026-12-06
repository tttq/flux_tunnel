//! 节点排序算法。
//!
//! 以平均延迟作为首要指标：延迟越低排名越靠前；延迟相同时比较丢包率，
//! 最后才用下载速度作为同延迟节点的补充参考。这样 DNS 与节点列表都会
//! 优先选择响应最快的 Cloudflare 边缘。

use std::cmp::Ordering;

use super::history::NodeResult;

pub fn sort_nodes(nodes: &mut [NodeResult], _download_enabled: bool) {
    nodes.sort_by(|a, b| {
        a.latency_avg
            .partial_cmp(&b.latency_avg)
            .unwrap_or(Ordering::Equal)
            .then_with(|| {
                a.loss_rate
                    .partial_cmp(&b.loss_rate)
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| {
                let da = a.download_mbps.unwrap_or(0.0);
                let db = b.download_mbps.unwrap_or(0.0);
                db.partial_cmp(&da).unwrap_or(Ordering::Equal)
            })
            .then_with(|| a.ip.cmp(&b.ip))
    });
    for (index, node) in nodes.iter_mut().enumerate() {
        node.rank = index + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(ip: &str, latency: f64, loss: f64, download: f64) -> NodeResult {
        NodeResult {
            rank: 0,
            ip: ip.to_string(),
            region: String::new(),
            location: String::new(),
            latency_avg: latency,
            latency_min: latency,
            latency_max: latency,
            loss_rate: loss,
            download_mbps: Some(download),
        }
    }

    #[test]
    fn sorts_by_latency_before_download_speed() {
        let mut nodes = vec![
            node("1.1.1.1", 80.0, 0.0, 100.0),
            node("2.2.2.2", 20.0, 0.0, 10.0),
            node("3.3.3.3", 20.0, 0.0, 50.0),
        ];
        sort_nodes(&mut nodes, true);
        assert_eq!(nodes[0].ip, "3.3.3.3");
        assert_eq!(nodes[1].ip, "2.2.2.2");
        assert_eq!(nodes[2].ip, "1.1.1.1");
        assert_eq!(nodes[0].rank, 1);
    }

    #[test]
    fn uses_loss_rate_to_break_latency_ties() {
        let mut nodes = vec![
            node("1.1.1.1", 20.0, 0.5, 100.0),
            node("2.2.2.2", 20.0, 0.0, 10.0),
        ];
        sort_nodes(&mut nodes, true);
        assert_eq!(nodes[0].ip, "2.2.2.2");
    }
}
