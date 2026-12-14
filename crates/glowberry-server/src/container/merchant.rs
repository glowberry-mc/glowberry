//! A villager's trading screen: two payment slots, the result and the
//! player's inventory.
//!
//! The menu works on a copy of the villager's offers, which only one player
//! can trade with at a time. Each trade taken is noted so the game thread
//! can tell the villager once the click is done.

use bytes::Bytes;
use glowberry_protocol::{
    Text, encode,
    item::ItemStack,
    packets::inventory::{MerchantOffer, MerchantOffers, OpenScreen},
};

use super::{ContainerKind, OpenContainer, PLAYER_SLOTS, menu_type_id, player_slot_from};
use crate::{
    entity::mob::villager::{Offer, costs},
    inventory::{Inventory, Known, MenuSlots, MenuSync, max_size, move_into, same_kind, take},
};

const PLAYER_START: usize = 3;
const HOTBAR_START: usize = PLAYER_START + 27;
const END: usize = PLAYER_START + PLAYER_SLOTS;

pub struct Merchant {
    /// The villager's network id.
    pub trader: i32,
    pub payments: [ItemStack; 2],
    result: ItemStack,
    pub offers: Vec<Offer>,
    /// The trade the player last picked, which payments are matched against
    /// first. Vanilla never treats the first trade as a hint.
    hint: i32,
    /// The offer the result comes from.
    active: Option<usize>,
    /// Offers traded during the current click, in order.
    pub traded: Vec<usize>,
    /// Whether the last change to the payments made a result, for the
    /// villager's yes or no.
    pub answer: Option<bool>,
}

/// What the client needs to show the villager's progress.
pub struct Progress {
    pub level: i32,
    pub xp: i32,
    pub show: bool,
}

impl Merchant {
    /// Finds the offer two stacks pay for in this order, checking only the
    /// picked trade when there is one.
    fn find(&self, a: &ItemStack, b: &ItemStack) -> Option<usize> {
        if let Ok(hint) = usize::try_from(self.hint)
            && hint > 0
            && hint < self.offers.len()
        {
            return self.offers[hint].paid_by(a, b).then_some(hint);
        }
        self.offers.iter().position(|offer| offer.paid_by(a, b))
    }

    /// Works out the result from the payments, trying them in both orders.
    fn update(&mut self) {
        self.active = None;
        let empty = ItemStack::EMPTY;
        let (a, b) = if self.payments[0].is_empty() {
            (&self.payments[1], &empty)
        } else {
            (&self.payments[0], &self.payments[1])
        };
        if a.is_empty() {
            self.result = ItemStack::EMPTY;
            return;
        }
        if self.offers.is_empty() {
            return;
        }
        let mut found = self.find(a, b);
        if found.is_none_or(|index| self.offers[index].out_of_stock()) {
            self.active = found;
            found = self.find(b, a);
        }
        match found.filter(|&index| !self.offers[index].out_of_stock()) {
            Some(index) => {
                self.active = Some(index);
                self.result = self.offers[index].sell.clone();
            }
            None => self.result = ItemStack::EMPTY,
        }
        self.answer = Some(!self.result.is_empty());
    }

    /// Pays for the active offer from the payment slots in either order.
    fn pay(&mut self) {
        let Some(index) = self.active else {
            return;
        };
        let offer = &mut self.offers[index];
        let [a, b] = &mut self.payments;
        let (first, second) = if offer.paid_by(a, b) {
            (a, b)
        } else if offer.paid_by(b, a) {
            (b, a)
        } else {
            return;
        };
        take(first, offer.cost_a());
        if !offer.buy_b.is_empty() {
            take(second, offer.buy_b.count());
        }
        offer.uses += 1;
        self.traded.push(index);
    }

    fn get<'a>(&'a self, slot: usize, inventory: &'a Inventory) -> &'a ItemStack {
        match slot {
            0 | 1 => &self.payments[slot],
            2 => &self.result,
            _ => inventory.slot(player_slot_from(slot, PLAYER_START)),
        }
    }
}

impl OpenContainer {
    /// Opens a villager's trading screen and sends its offers.
    pub fn open_merchant(
        id: i32,
        trader: i32,
        title: &Text,
        offers: Vec<Offer>,
        progress: Progress,
        inventory: &Inventory,
        send: &mut impl FnMut(Bytes),
    ) -> Self {
        send(encode(&OpenScreen {
            container_id: id,
            menu_type: menu_type_id("minecraft:merchant"),
            title,
        }));
        let mut screen = Self {
            sync: MenuSync::new(id, vec![Known::Stack(ItemStack::EMPTY); END]),
            carried: ItemStack::EMPTY,
            kind: ContainerKind::Merchant(Box::new(Merchant {
                trader,
                payments: [ItemStack::EMPTY; 2],
                result: ItemStack::EMPTY,
                offers,
                hint: 0,
                active: None,
                traded: Vec::new(),
                answer: None,
            })),
        };
        screen.send_all(inventory, &NoBlocks, send);
        screen.send_offers(progress, send);
        screen
    }

    pub fn merchant(&self) -> Option<&Merchant> {
        match &self.kind {
            ContainerKind::Merchant(merchant) => Some(merchant),
            _ => None,
        }
    }

    pub fn merchant_mut(&mut self) -> Option<&mut Merchant> {
        match &mut self.kind {
            ContainerKind::Merchant(merchant) => Some(merchant),
            _ => None,
        }
    }

    /// Sends the offers as they stand, unless there are none.
    pub fn send_offers(&self, progress: Progress, send: &mut impl FnMut(Bytes)) {
        let Some(merchant) = self
            .merchant()
            .filter(|merchant| !merchant.offers.is_empty())
        else {
            return;
        };
        let offers: Vec<_> = merchant
            .offers
            .iter()
            .map(|offer| MerchantOffer {
                buy: &offer.buy,
                buy_b: &offer.buy_b,
                sell: &offer.sell,
                out_of_stock: offer.out_of_stock(),
                uses: offer.uses,
                max_uses: offer.max_uses,
                xp: offer.xp,
                special_price: offer.special_price,
                price_multiplier: offer.price_multiplier,
                demand: offer.demand,
            })
            .collect();
        send(encode(&MerchantOffers {
            container_id: self.id(),
            offers: &offers,
            level: progress.level,
            xp: progress.xp,
            show_progress: progress.show,
            can_restock: true,
        }));
    }

    /// Replaces the menu's copy of the offers, as after a level up, and
    /// works the result out again.
    pub fn refresh_offers(&mut self, offers: Vec<Offer>) {
        if let Some(merchant) = self.merchant_mut() {
            merchant.offers = offers;
            merchant.update();
        }
    }

    /// The player picked a trade: what sits in the payment slots goes back
    /// to the inventory, then the trade's costs come out of it.
    pub fn select_trade(&mut self, index: i32, inventory: &mut Inventory) {
        let ContainerKind::Merchant(merchant) = &mut self.kind else {
            return;
        };
        merchant.hint = index;
        let Some(offer) = usize::try_from(index)
            .ok()
            .and_then(|index| merchant.offers.get(index))
            .cloned()
        else {
            return;
        };
        let mut view = View {
            merchant,
            inventory,
        };
        let mut changed = false;
        for slot in 0..2 {
            let mut old = view.merchant.payments[slot].clone();
            if old.is_empty() {
                continue;
            }
            if !move_into(&mut view, &mut old, PLAYER_START..END, true) {
                if changed {
                    view.merchant.update();
                }
                return;
            }
            view.merchant.payments[slot] = old;
            changed = true;
        }
        if view.merchant.payments.iter().all(ItemStack::is_empty) {
            changed |= view.fill(0, &offer.buy);
            if !offer.buy_b.is_empty() {
                changed |= view.fill(1, &offer.buy_b);
            }
        }
        if changed {
            view.merchant.update();
        }
    }
}

/// The menu has no blocks behind it.
struct NoBlocks;

impl super::BlockEntityStore for NoBlocks {
    fn storage_slot(
        &self,
        _: glowberry_protocol::packets::block::BlockPos,
        _: usize,
    ) -> &ItemStack {
        &ItemStack::EMPTY
    }
    fn set_storage_slot(
        &mut self,
        _: glowberry_protocol::packets::block::BlockPos,
        _: usize,
        _: ItemStack,
    ) {
    }
}

pub(super) struct ReadView<'a> {
    pub merchant: &'a Merchant,
    pub inventory: &'a Inventory,
}

impl MenuSlots for ReadView<'_> {
    fn len(&self) -> usize {
        END
    }
    fn get(&self, slot: usize) -> &ItemStack {
        self.merchant.get(slot, self.inventory)
    }
    fn set(&mut self, _: usize, _: ItemStack) {}
    fn get_swap(&self, _: i8) -> Option<&ItemStack> {
        None
    }
    fn set_swap(&mut self, _: i8, _: ItemStack) {}
    fn add_or_throw(&mut self, _: ItemStack) {}
    fn throw(&mut self, _: ItemStack) {}
    fn creative(&self) -> bool {
        false
    }
    fn quick_move_slot(&mut self, _: usize) {}
}

pub(super) struct View<'a> {
    pub merchant: &'a mut Merchant,
    pub inventory: &'a mut Inventory,
}

impl View<'_> {
    /// Gathers stacks a cost names from the inventory into a payment slot,
    /// up to a full stack. Returns whether anything moved.
    fn fill(&mut self, payment: usize, cost: &ItemStack) -> bool {
        let mut moved = false;
        for slot in PLAYER_START..END {
            let mut stack = self.get(slot).clone();
            let current = &self.merchant.payments[payment];
            if !costs(cost, &stack) || !current.is_empty() && !same_kind(&stack, current) {
                continue;
            }
            let max = max_size(&stack);
            let count = (max - current.count()).min(stack.count());
            let paid = current.count() + count;
            let next = stack.with_count(paid);
            take(&mut stack, count);
            self.set(slot, stack);
            self.merchant.payments[payment] = next;
            moved = true;
            if paid >= max {
                break;
            }
        }
        moved
    }
}

impl MenuSlots for View<'_> {
    fn len(&self) -> usize {
        END
    }
    fn get(&self, slot: usize) -> &ItemStack {
        self.merchant.get(slot, self.inventory)
    }
    fn set(&mut self, slot: usize, stack: ItemStack) {
        match slot {
            0 | 1 => self.merchant.payments[slot] = stack,
            2 => self.merchant.result = stack,
            _ => self
                .inventory
                .set_slot(player_slot_from(slot, PLAYER_START), stack),
        }
    }
    fn is_result(&self, slot: usize) -> bool {
        slot == 2
    }
    fn get_swap(&self, button: i8) -> Option<&ItemStack> {
        self.inventory.get_swap(button)
    }
    fn set_swap(&mut self, button: i8, stack: ItemStack) {
        self.inventory.set_swap(button, stack);
    }
    fn is_same_swap_slot(&self, slot: usize, button: i8) -> bool {
        (0..=8).contains(&button) && slot == HOTBAR_START + button as usize
    }
    fn add_or_throw(&mut self, stack: ItemStack) {
        self.inventory.add_or_throw(stack);
    }
    fn throw(&mut self, stack: ItemStack) {
        self.inventory.push_thrown(stack);
    }
    fn creative(&self) -> bool {
        self.inventory.creative()
    }
    fn quick_move_slot(&mut self, slot: usize) {
        let mut moving = self.get(slot).clone();
        let range = match slot {
            0 | 1 => PLAYER_START..END,
            _ if slot < HOTBAR_START => HOTBAR_START..END,
            _ => PLAYER_START..HOTBAR_START,
        };
        if move_into(self, &mut moving, range, false) {
            self.set(slot, moving);
            self.on_slot_changed(slot);
        }
    }
    fn on_slot_changed(&mut self, slot: usize) {
        if slot < 2 {
            self.merchant.update();
        }
    }
    fn result_quick_move_target(&self) -> Option<std::ops::Range<usize>> {
        Some(PLAYER_START..END)
    }
    fn on_take_result(&mut self, _item: glowberry_data::ItemId, _count: i32) {
        self.merchant.pay();
        self.merchant.update();
    }
}

#[cfg(test)]
mod tests {
    use glowberry_data::ItemId;

    use super::*;

    fn stack(name: &str, count: i32) -> ItemStack {
        ItemStack::new(ItemId::from_name(name).unwrap(), count, None)
    }

    fn offer(buy: ItemStack, sell: ItemStack, max_uses: i32) -> Offer {
        Offer {
            buy,
            buy_b: ItemStack::EMPTY,
            sell,
            uses: 0,
            max_uses,
            reward_exp: true,
            special_price: 0,
            demand: 0,
            price_multiplier: 0.05,
            xp: 2,
        }
    }

    fn merchant(offers: Vec<Offer>) -> Merchant {
        Merchant {
            trader: 1,
            payments: [ItemStack::EMPTY; 2],
            result: ItemStack::EMPTY,
            offers,
            hint: 0,
            active: None,
            traded: Vec::new(),
            answer: None,
        }
    }

    #[test]
    fn payment_in_the_second_slot_still_trades() {
        let mut merchant = merchant(vec![offer(
            stack("minecraft:wheat", 20),
            stack("minecraft:emerald", 1),
            16,
        )]);
        merchant.payments[1] = stack("minecraft:wheat", 45);
        merchant.update();
        assert_eq!(merchant.result.item().name(), "minecraft:emerald");
        merchant.result = ItemStack::EMPTY;
        merchant.pay();
        merchant.update();
        assert_eq!(merchant.payments[1].count(), 25);
        assert_eq!(merchant.offers[0].uses, 1);
        assert_eq!(merchant.traded, [0]);
        // Five left: not enough for another.
        merchant.pay();
        merchant.update();
        merchant.pay();
        merchant.update();
        assert_eq!(merchant.payments[1].count(), 5);
        assert!(merchant.result.is_empty());
        assert_eq!(merchant.answer, Some(false));
    }

    #[test]
    fn an_offer_out_of_stock_gives_nothing() {
        let mut merchant = merchant(vec![offer(
            stack("minecraft:wheat", 20),
            stack("minecraft:emerald", 1),
            1,
        )]);
        merchant.payments[0] = stack("minecraft:wheat", 64);
        merchant.update();
        merchant.pay();
        merchant.update();
        assert!(merchant.result.is_empty());
        assert_eq!(merchant.payments[0].count(), 44);
    }

    #[test]
    fn a_picked_trade_only_matches_itself() {
        let mut merchant = merchant(vec![
            offer(
                stack("minecraft:wheat", 20),
                stack("minecraft:emerald", 1),
                16,
            ),
            offer(
                stack("minecraft:carrot", 22),
                stack("minecraft:emerald", 1),
                16,
            ),
        ]);
        merchant.payments[0] = stack("minecraft:wheat", 20);
        merchant.hint = 1;
        merchant.update();
        assert!(merchant.result.is_empty());
        // The first trade is never a hint, so every offer is tried.
        merchant.hint = 0;
        merchant.update();
        assert_eq!(merchant.active, Some(0));
    }
}
