// Moore::<State, Control, State, next_state, current, State::WaitAluOrMem, Fpga>  (<std>/fsm.wire)
`timescale 1ns / 1ns
module Moore__S_5State__I_7Control__O_5State__step_10next_state__out_7current__init_x8__D_Fpga (
    input wire clk,
    input wire [4:0] x,
    output wire [3:0] y
);
    localparam [3:0] State_FetchInstr = 4'd1;
    localparam [3:0] State_WaitInstr = 4'd2;
    localparam [3:0] State_Execute = 4'd4;
    localparam [3:0] State_WaitAluOrMem = 4'd8;
    reg [3:0] state;
    initial state = 4'd8;
    wire state_t0 = x[3];
    reg [3:0] state_t1;
    always @* begin
        case (state)
            State_FetchInstr: state_t1 = State_WaitInstr;
            State_WaitInstr: state_t1 = state_t0 ? State_WaitInstr : State_Execute;
            State_Execute: state_t1 = x[0] ? State_WaitAluOrMem : State_FetchInstr;
            default: state_t1 = x[1] | state_t0 | x[2] ? State_WaitAluOrMem : State_FetchInstr;
        endcase
    end
    always @(posedge clk) begin
        state <= ~x[4] ? State_WaitAluOrMem : state_t1;
    end
    assign y = state;
endmodule
