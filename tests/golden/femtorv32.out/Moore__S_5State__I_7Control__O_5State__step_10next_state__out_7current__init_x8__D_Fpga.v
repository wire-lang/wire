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
    wire _t11 = x[3];
    wire [3:0] _t20 = x[0] ? State_WaitAluOrMem : State_FetchInstr;
    wire [3:0] _t28 = x[1] | _t11 | x[2] ? State_WaitAluOrMem : State_FetchInstr;
    wire [3:0] _t29 = state == State_Execute ? _t20 : _t28;
    wire [3:0] _t30 = state == State_WaitInstr ? (_t11 ? State_WaitInstr : State_Execute) : _t29;
    wire [3:0] _t31 = state == State_FetchInstr ? State_WaitInstr : _t30;
    wire [3:0] _t32 = ~x[4] ? State_WaitAluOrMem : _t31;
    always @(posedge clk) begin
        state <= _t32;
    end
    assign y = state;
endmodule
