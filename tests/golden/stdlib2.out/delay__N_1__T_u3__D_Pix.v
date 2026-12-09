// delay::<1, u<3>, Pix>  (<std>/root.wire)
`timescale 1ns / 1ns
module delay__N_1__T_u3__D_Pix (
    input wire pclk,
    input wire [2:0] x,
    output wire [2:0] y
);
    reg [2:0] stages;
    always @(posedge pclk) begin
        stages <= x;
    end
    assign y = stages;
endmodule
