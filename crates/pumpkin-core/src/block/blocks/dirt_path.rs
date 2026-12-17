use std::sync::Arc;

use crate::block::{
    BlockBehaviour, CanPlaceAtArgs, GetStateForNeighborUpdateArgs, OnPlaceArgs,
    OnScheduledTickArgs, PathComputationType, push_entities_up,
};
use crate::world::World;
use crate::world::game_event::GameEventContext;
use pumpkin_data::{
    Block, BlockDirection, BlockState, BlockStateId,
    game_event::GameEvent,
    tag::{self, Taggable},
};
use pumpkin_macros::pumpkin_block;
use pumpkin_util::math::position::BlockPos;
use pumpkin_world::tick::TickPriority;
use pumpkin_world::world::BlockAccessor;
use pumpkin_world::world::BlockFlags;

#[pumpkin_block("minecraft:dirt_path")]
pub struct DirtPathBlock;

impl BlockBehaviour for DirtPathBlock {
    fn on_scheduled_tick(&self, args: OnScheduledTickArgs<'_>) {
        turn_to_base_block(args.world, args.position);
    }

    fn on_place(&self, args: OnPlaceArgs<'_>) -> BlockStateId {
        let dirt = Block::DIRT.default_state;
        if !can_place_at(args.world, args.position) {
            push_entities_up(args.world, args.block.default_state, dirt, args.position);
            return dirt.id;
        }

        args.block.default_state.id
    }

    fn get_state_for_neighbor_update(
        &self,
        args: GetStateForNeighborUpdateArgs<'_>,
    ) -> BlockStateId {
        if args.direction == BlockDirection::Up && !can_place_at(args.world, args.position) {
            args.world
                .schedule_block_tick(args.block, *args.position, 1, TickPriority::Normal);
        }
        args.state_id
    }

    fn can_place_at(&self, args: CanPlaceAtArgs<'_>) -> bool {
        can_place_at(args.block_accessor, args.position)
    }

    fn is_pathfindable(&self, _state: &BlockState, _computation_type: PathComputationType) -> bool {
        false
    }
}

/// Vanilla `PathBlock.turnToBaseBlock`: raises entities sitting on the taller dirt
/// shape before the block change and reports the change game event.
fn turn_to_base_block(world: &Arc<World>, pos: &BlockPos) {
    let state = world.get_block_state(pos);
    let dirt = Block::DIRT.default_state;
    push_entities_up(world, state, dirt, pos);
    world.set_block_state(pos, dirt.id, BlockFlags::NOTIFY_ALL);
    world.emit_game_event_with_context(
        GameEvent::BlockChange.name(),
        pos.to_centered_f64(),
        &GameEventContext::new(None, Some(dirt)),
    );
}

fn can_place_at(world: &dyn BlockAccessor, block_pos: &BlockPos) -> bool {
    let above_pos = block_pos.up();
    let state = world.get_block_state(&above_pos);
    !state.is_solid()
        || world
            .get_block(&above_pos)
            .has_tag(&tag::Block::MINECRAFT_FENCE_GATES)
}
