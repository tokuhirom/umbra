//! メモリ上のカード。書き込みの途中で電源を切ったことにできる。

use std::collections::{BTreeMap, BTreeSet};

use umbra_fat::{BLOCK_LEN, Block, BlockDevice};

/// 区画の先頭。
pub const START: u32 = 64;
const RESERVED: u32 = 32;
const FAT_LEN: u32 = 520;
const CLUSTERS: u32 = 66_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerOff;

#[derive(Clone, Default)]
pub struct Card {
    blocks: BTreeMap<u32, Block>,
    pub reads: usize,
    pub writes: usize,
    /// あと何ブロック書いたら電源が切れるか。
    pub power: Option<usize>,
    cluster_blocks: u32,
}

impl Card {
    /// 区画表を持つ、空の FAT32 のカード。
    pub fn new(cluster_blocks: u8) -> Self {
        let mut card = Self { cluster_blocks: cluster_blocks.into(), ..Self::default() };
        let total = RESERVED + 2 * FAT_LEN + CLUSTERS * u32::from(cluster_blocks);
        let mut block = [0; BLOCK_LEN];
        block[446 + 4] = 0x0c;
        put(&mut block, 446 + 8, &START.to_le_bytes());
        put(&mut block, 446 + 12, &total.to_le_bytes());
        put(&mut block, 510, &[0x55, 0xaa]);
        card.blocks.insert(0, block);

        let mut boot = [0; BLOCK_LEN];
        put(&mut boot, 0, b"\xeb\x58\x90umbra   ");
        put(&mut boot, 11, &512u16.to_le_bytes());
        boot[13] = cluster_blocks;
        put(&mut boot, 14, &(RESERVED as u16).to_le_bytes());
        boot[16] = 2;
        boot[21] = 0xf8;
        put(&mut boot, 24, &[63, 0, 255, 0]);
        put(&mut boot, 28, &START.to_le_bytes());
        put(&mut boot, 32, &total.to_le_bytes());
        put(&mut boot, 36, &FAT_LEN.to_le_bytes());
        put(&mut boot, 44, &2u32.to_le_bytes());
        put(&mut boot, 48, &1u16.to_le_bytes());
        put(&mut boot, 50, &6u16.to_le_bytes());
        put(&mut boot, 66, b"\x29\x12\x34\x56\x78NO NAME    FAT32   ");
        put(&mut boot, 510, &[0x55, 0xaa]);
        let mut info = [0; BLOCK_LEN];
        put(&mut info, 0, b"RRaA");
        put(&mut info, 484, b"rrAa");
        put(&mut info, 488, &(CLUSTERS - 1).to_le_bytes());
        put(&mut info, 492, &3u32.to_le_bytes());
        put(&mut info, 510, &[0x55, 0xaa]);
        for copy in [0, 6] {
            card.blocks.insert(START + copy, boot);
            card.blocks.insert(START + copy + 1, info);
        }
        let mut table = [0; BLOCK_LEN];
        for (i, value) in [0x0fff_fff8u32, 0x0fff_ffff, 0x0fff_ffff].iter().enumerate() {
            put(&mut table, i * 4, &value.to_le_bytes());
        }
        for copy in 0..2 {
            card.blocks.insert(START + RESERVED + copy * FAT_LEN, table);
        }
        card
    }

    pub fn block(&self, at: u32) -> Block {
        self.blocks.get(&at).copied().unwrap_or([0; BLOCK_LEN])
    }

    pub fn put_block(&mut self, at: u32, block: Block) {
        self.blocks.insert(at, block);
    }

    pub fn data_start(&self) -> u32 {
        START + RESERVED + 2 * FAT_LEN
    }

    pub fn table_start(&self) -> u32 {
        START + RESERVED
    }

    fn entry(&self, cluster: u32) -> u32 {
        let block = self.block(START + RESERVED + cluster / 128);
        let at = cluster as usize % 128 * 4;
        u32::from_le_bytes(block[at..at + 4].try_into().unwrap()) & 0x0fff_ffff
    }

    fn chain(&self, first: u32) -> Vec<u32> {
        let mut chain = vec![first];
        loop {
            let next = self.entry(*chain.last().unwrap());
            if next >= 0x0fff_fff8 {
                return chain;
            }
            assert!((2..CLUSTERS + 2).contains(&next), "{first} からの続き {next} がおかしい");
            assert!(chain.len() < CLUSTERS as usize, "輪になっている");
            chain.push(next);
        }
    }

    /// どのクラスタも 2 つのファイルから指されていないことを確かめ、使われないまま残った数を返す。
    /// `allow_shared` なら、同じファイルが 2 つの名前を持つことを許す。
    pub fn check(&self, allow_shared: bool) -> usize {
        let mut used = BTreeSet::new();
        self.check_folder(2, allow_shared, &mut used, &mut BTreeSet::new());
        let taken = (2..CLUSTERS + 2).filter(|&c| self.entry(c) != 0);
        taken.filter(|c| !used.contains(c)).count()
    }

    fn check_folder(
        &self,
        first: u32,
        allow_shared: bool,
        used: &mut BTreeSet<u32>,
        starts: &mut BTreeSet<u32>,
    ) {
        let chain = self.chain(first);
        for &cluster in &chain {
            assert!(used.insert(cluster), "フォルダのクラスタ {cluster} が重なっている");
        }
        let blocks = chain.iter().flat_map(|c| {
            let start = self.data_start() + (c - 2) * self.cluster_blocks;
            start..start + self.cluster_blocks
        });
        for slot in blocks.flat_map(|at| self.block(at).as_chunks::<32>().0.to_vec()) {
            let number = |at| u32::from(u16::from_le_bytes([slot[at], slot[at + 1]]));
            let cluster = number(20) << 16 | number(26);
            match (slot[0], slot[11]) {
                (0, _) => return,
                (0xe5 | b'.', _) | (_, 0x0f) => {}
                (_, 0x10) => self.check_folder(cluster, allow_shared, used, starts),
                _ => {
                    let len = number(30) << 16 | number(28);
                    assert_eq!(len == 0, cluster == 0);
                    if cluster == 0 || (!starts.insert(cluster) && allow_shared) {
                        continue;
                    }
                    let chain = self.chain(cluster);
                    assert!(chain.len() as u32 >= len.div_ceil(self.cluster_blocks * 512));
                    for cluster in chain {
                        assert!(used.insert(cluster), "クラスタ {cluster} が重なっている");
                    }
                }
            }
        }
    }

    /// 区画だけの中身。
    pub fn volume(&self) -> Vec<u8> {
        let total = RESERVED + 2 * FAT_LEN + CLUSTERS * self.cluster_blocks;
        (START..START + total).flat_map(|at| self.block(at)).collect()
    }
}

fn put(block: &mut Block, at: usize, data: &[u8]) {
    block[at..at + data.len()].copy_from_slice(data);
}

impl BlockDevice for Card {
    type Error = PowerOff;

    fn read(&mut self, start: u32, blocks: &mut [Block]) -> Result<(), PowerOff> {
        if self.power == Some(0) {
            return Err(PowerOff);
        }
        for (at, block) in (start..).zip(blocks) {
            self.reads += 1;
            *block = self.block(at);
        }
        Ok(())
    }

    fn write(&mut self, start: u32, blocks: &[Block]) -> Result<(), PowerOff> {
        for (at, block) in (start..).zip(blocks) {
            match &mut self.power {
                Some(0) => return Err(PowerOff),
                Some(left) => *left -= 1,
                None => {}
            }
            self.writes += 1;
            self.blocks.insert(at, *block);
        }
        Ok(())
    }
}
