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
    reg [3:0] _t31;
    always @* begin
        case (state)
            State_FetchInstr: _t31 = State_WaitInstr;
            State_WaitInstr: _t31 = _t11 ? State_WaitInstr : State_Execute;
            State_Execute: _t31 = x[0] ? State_WaitAluOrMem : State_FetchInstr;
            default: _t31 = x[1] | _t11 | x[2] ? State_WaitAluOrMem : State_FetchInstr;
        endcase
    end
    always @(posedge clk) begin
        state <= ~x[4] ? State_WaitAluOrMem : _t31;
    end
    assign y = state;
endmodule
