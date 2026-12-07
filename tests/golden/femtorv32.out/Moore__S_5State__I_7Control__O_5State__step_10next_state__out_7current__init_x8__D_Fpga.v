`timescale 1ns / 1ns
module Moore__S_5State__I_7Control__O_5State__step_10next_state__out_7current__init_x8__D_Fpga (
    input wire clk,
    input wire [4:0] x,
    output wire [3:0] y
);
    reg [3:0] state;
    initial state = 4'd8;
    wire _t11 = x[3];
    wire [3:0] _t29 = state == 4'd4 ? (x[0] ? 4'd8 : 4'd1) : x[1] | _t11 | x[2] ? 4'd8 : 4'd1;
    wire [3:0] _t30 = state == 4'd2 ? (_t11 ? 4'd2 : 4'd4) : _t29;
    wire [3:0] _t31 = state == 4'd1 ? 4'd2 : _t30;
    wire [3:0] _t32 = ~x[4] ? 4'd8 : _t31;
    always @(posedge clk) begin
        state <= _t32;
    end
    assign y = state;
endmodule
