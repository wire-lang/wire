// Moore::<State, Control, State, next_state, current, State::WaitAluOrMem, Fpga>  (<std>/fsm.wire)
`timescale 1ns / 1ns
module Moore (
    input wire clk,
    // x: Control
    //   [4] reset
    //   [3] rbusy
    //   [2] wbusy
    //   [1] alu_busy
    //   [0] need_to_wait
    input wire [4:0] x,
    output wire [3:0] y
);
    localparam [3:0] State_FetchInstr = 4'd1;
    localparam [3:0] State_WaitInstr = 4'd2;
    localparam [3:0] State_Execute = 4'd4;
    localparam [3:0] State_WaitAluOrMem = 4'd8;
    reg [3:0] state;
    initial state = 4'd8;
    wire x_reset = x[4];
    wire x_rbusy = x[3];
    wire x_need_to_wait = x[0];
    wire x_alu_busy = x[1];
    wire x_wbusy = x[2];
    wire [3:0] state_t0 = x_alu_busy | x_rbusy | x_wbusy ? State_WaitAluOrMem : State_FetchInstr;
    reg [3:0] state_t1;
    always @* begin
        case (state)
            State_FetchInstr: state_t1 = State_WaitInstr;
            State_WaitInstr: state_t1 = x_rbusy ? State_WaitInstr : State_Execute;
            State_Execute: state_t1 = x_need_to_wait ? State_WaitAluOrMem : State_FetchInstr;
            default: state_t1 = state_t0;
        endcase
    end
    always @(posedge clk) begin
        state <= ~x_reset ? State_WaitAluOrMem : state_t1;
    end
    assign y = state;
endmodule
